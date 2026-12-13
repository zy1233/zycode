//! Stdio servers: the tests of `packages/pi-mcp/tests/test_mcp_connection.py`, against the test
//! server of this crate.

mod support;

use std::time::{Duration, Instant};

use serde_json::json;
use support::*;
use tokio_util::sync::CancellationToken;
use zycode_core::ContentBlock;
use zycode_mcp::{NO_SERVERS, State};

fn mock() -> zycode_mcp::ClientMcpServer {
    stdio_server("mock", &[])
}

// -- connecting and registering ----------------------------------------------------------------

/// A time limit too large for a `Duration` (`PI_MCP_STARTUP_TIMEOUT=1e30`, which `pi-python`
/// takes) is no limit: the server starts and its tools answer.
#[tokio::test]
async fn a_huge_time_limit_is_no_limit() {
    let mut lab = Lab::new();
    let manager = lab
        .start_with(vec![mock()], settings(1e30, 1e300), true)
        .await;
    assert_eq!(state(&manager, "mock"), State::Ready);
    assert_eq!(
        text(&manager, "mcp__mock__echo", json!({"text": "hi"})).await,
        "echo: hi"
    );
    lab.close().await;
}

#[tokio::test]
async fn each_tool_of_the_server_is_registered_with_a_prefixed_name() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    let mut got = names(&manager);
    got.sort();
    let mut want: Vec<String> = TOOLS.iter().map(|t| format!("mcp__mock__{t}")).collect();
    want.sort();
    assert_eq!(got, want);
}

#[tokio::test]
async fn a_tool_has_its_schema_description_and_label() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    let add = tool(&manager, "mcp__mock__add");
    let parameters = add.parameters();
    let mut properties: Vec<&String> = parameters["properties"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    properties.sort();
    assert_eq!(properties, ["a", "b"]);
    // LangChain's tool_call_schema: the description joins the schema of the tool
    assert_eq!(parameters["description"], "Add two numbers.");
    assert_eq!(add.description(), "Add two numbers.");
    assert_eq!(add.label(), "mock: add");
}

#[tokio::test]
async fn the_annotations_of_the_server_are_kept() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    let readonly = tool(&manager, "mcp__mock__readonly").annotations().unwrap();
    assert_eq!(readonly.read_only_hint, Some(true));
    assert_eq!(readonly.destructive_hint, None);
    assert!(tool(&manager, "mcp__mock__echo").annotations().is_none());
}

#[tokio::test]
async fn a_tool_called_like_a_builtin_does_not_take_its_place() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    assert!(!names(&manager).contains(&"bash".to_string()));
    assert_eq!(
        text(&manager, "mcp__mock__bash", json!({})).await,
        "not the real bash"
    );
}

#[tokio::test]
async fn nothing_is_said_when_all_is_well() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    assert!(lab.notices().is_empty());
    assert_eq!(state(&manager, "mock"), State::Ready);
}

#[tokio::test]
async fn two_servers_start_side_by_side() {
    let mut lab = Lab::new();
    let manager = lab
        .start(vec![stdio_server("one", &[]), stdio_server("two", &[])])
        .await;

    let got = names(&manager);
    assert!(got.contains(&"mcp__one__echo".into()) && got.contains(&"mcp__two__echo".into()));
}

#[tokio::test]
async fn start_returns_before_any_server_has_answered() {
    let mut lab = Lab::new();
    let manager = lab.start_with(vec![mock()], standard(), false).await;

    assert_eq!(state(&manager, "mock"), State::Starting);
    assert!(manager.tools().is_empty());
    settled(&manager).await;
    assert!(!manager.tools().is_empty());
}

#[tokio::test]
#[expect(
    clippy::disallowed_methods,
    reason = "compares two canonical forms of one folder, so the verbatim form is on both sides"
)]
async fn the_server_runs_in_the_directory_of_the_session() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    let cwd = text(&manager, "mcp__mock__cwd", json!({})).await;
    assert_eq!(
        std::fs::canonicalize(cwd).unwrap(),
        std::fs::canonicalize(lab.dir.path()).unwrap()
    );
}

#[tokio::test]
async fn the_same_server_name_twice_uses_the_first_and_says_so() {
    let mut lab = Lab::new();
    let manager = lab
        .start(vec![
            stdio_server("same", &[]),
            command_server("same", "no-such-cmd"),
        ])
        .await;

    assert_eq!(manager.connections().len(), 1);
    assert_eq!(state(&manager, "same"), State::Ready);
    assert!(
        lab.notices()
            .iter()
            .any(|n| n.contains("\"same\"") && n.contains("twice"))
    );
}

#[tokio::test]
async fn a_long_tool_list_comes_in_pages() {
    let mut lab = Lab::new();
    let manager = lab
        .start(vec![stdio_server(
            "mock",
            &[("PI_MCP_TEST_PAGE_SIZE", "5")],
        )])
        .await;

    assert_eq!(manager.tools().len(), TOOLS.len());
}

// -- calling tools -----------------------------------------------------------------------------

#[tokio::test]
async fn a_text_result() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    let result = call(&manager, "mcp__mock__echo", json!({"text": "hi"}))
        .await
        .unwrap();

    assert_eq!(text_of(&result), "echo: hi");
    assert_eq!(
        result.details,
        json!({"mcp": {"server": "mock", "tool": "echo"}})
    );
}

#[tokio::test]
async fn arguments_reach_the_server() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    assert_eq!(
        text(&manager, "mcp__mock__add", json!({"a": 2, "b": 40})).await,
        "42"
    );
}

#[tokio::test]
async fn an_error_result_fails_with_the_text_of_the_server_and_does_not_end_it() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    let error = call(&manager, "mcp__mock__fail", json!({"message": "boom"}))
        .await
        .unwrap_err();
    assert_eq!(error, "Error executing tool fail: boom");

    assert_eq!(
        text(&manager, "mcp__mock__echo", json!({"text": "again"})).await,
        "echo: again"
    );
    assert_eq!(state(&manager, "mock"), State::Ready);
}

#[tokio::test]
async fn a_result_with_only_structured_content_becomes_json_text() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    let text = text(&manager, "mcp__mock__structured", json!({})).await;

    assert_eq!(text, r#"{"answer": 42, "items": ["a", "b"]}"#);
}

#[tokio::test]
async fn a_tool_with_an_output_schema_must_give_structured_content() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    let error = call(&manager, "mcp__mock__no_structure", json!({}))
        .await
        .unwrap_err();

    assert_eq!(
        error,
        "Tool no_structure has an output schema but did not return structured content"
    );
}

#[tokio::test]
async fn a_big_result_is_cut_and_the_note_says_so() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    let result = call(&manager, "mcp__mock__big", json!({"size": 200_000}))
        .await
        .unwrap();

    let [first, note] = &result.content[..] else {
        panic!("two blocks: {:?}", result.content.len());
    };
    assert_eq!(first.as_text().unwrap(), "x".repeat(50 * 1024));
    assert_eq!(
        note.as_text().unwrap(),
        "[Output cut: the first 50.0KB of 195.3KB are shown.]"
    );
}

#[tokio::test]
async fn an_image_is_passed_on() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    let result = call(&manager, "mcp__mock__image", json!({})).await.unwrap();

    assert!(
        matches!(&result.content[..], [ContentBlock::Image { mime_type, .. }] if mime_type == "image/png")
    );
}

#[tokio::test]
async fn calls_to_one_server_run_side_by_side() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;
    let started = Instant::now();

    let (a, b) = tokio::join!(
        call(&manager, "mcp__mock__slow", json!({"seconds": 1.0})),
        call(&manager, "mcp__mock__slow", json!({"seconds": 1.0})),
    );

    assert!(a.is_ok() && b.is_ok());
    assert!(started.elapsed() < Duration::from_millis(1800));
}

#[tokio::test]
async fn a_call_that_takes_too_long_ends_and_the_server_stays_usable() {
    let mut lab = Lab::new();
    let manager = lab
        .start_with(vec![mock()], settings(30.0, 0.5), true)
        .await;

    let error = call(&manager, "mcp__mock__slow", json!({"seconds": 20}))
        .await
        .unwrap_err();
    assert_eq!(
        error,
        "MCP server \"mock\" did not answer the call of \"slow\" within 0.5 s."
    );

    assert_eq!(
        text(&manager, "mcp__mock__echo", json!({"text": "x"})).await,
        "echo: x"
    );
    assert_eq!(state(&manager, "mock"), State::Ready);
}

#[tokio::test]
async fn aborting_ends_a_call_at_once() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;
    let stop = CancellationToken::new();
    let call = call_with(
        &manager,
        "mcp__mock__slow",
        json!({"seconds": 30}),
        stop.clone(),
    );
    let abort = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        stop.cancel();
    };

    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(call, abort) })
            .await
            .expect("the abort did not end the call");

    assert_eq!(result.unwrap_err(), "Operation aborted");
    assert_eq!(
        text(&manager, "mcp__mock__echo", json!({"text": "x"})).await,
        "echo: x"
    );
}

#[tokio::test]
async fn a_signal_that_is_already_aborted_sends_nothing() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;
    let pid = server_pid(&manager, "mcp__mock__pid").await;
    let stop = CancellationToken::new();
    stop.cancel();

    // `crash` would end the server if it went out
    let error = call_with(&manager, "mcp__mock__crash", json!({}), stop)
        .await
        .unwrap_err();

    assert_eq!(error, "Operation aborted");
    assert_eq!(server_pid(&manager, "mcp__mock__pid").await, pid);
}

#[tokio::test]
async fn dropping_the_caller_leaves_the_server_usable() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    let dropped = tokio::time::timeout(
        Duration::from_millis(500),
        call(&manager, "mcp__mock__slow", json!({"seconds": 30})),
    )
    .await;

    assert!(dropped.is_err());
    assert_eq!(
        text(&manager, "mcp__mock__echo", json!({"text": "x"})).await,
        "echo: x"
    );
    assert_eq!(state(&manager, "mock"), State::Ready);
}

// -- a server that does not start --------------------------------------------------------------

#[tokio::test]
async fn a_missing_command_is_reported_once_and_has_no_tools() {
    let mut lab = Lab::new();
    let manager = lab
        .start(vec![command_server("ghost", "no-such-command-pi-mcp")])
        .await;

    let ghost = connection(&manager, "ghost");
    assert_eq!(ghost.state(), State::Failed);
    assert_eq!(
        ghost.error().unwrap(),
        "command not found: \"no-such-command-pi-mcp\". Check that it is on PATH."
    );
    assert!(manager.tools().is_empty());
    let notices = lab.notices();
    assert_eq!(notices.len(), 1);
    assert!(notices[0].starts_with("MCP server \"ghost\" did not start: command not found"));
    assert!(notices[0].contains("Its tools are not available in this session."));
}

#[tokio::test]
async fn a_server_that_ends_at_once_is_reported_and_its_stderr_is_in_the_log() {
    let mut lab = Lab::new();
    let manager = lab
        .start(vec![stdio_server("mock", &[("PI_MCP_TEST_EXIT", "1")])])
        .await;

    assert_eq!(state(&manager, "mock"), State::Failed);
    let notices = lab.notices();
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("MCP server \"mock\" did not start:"));
    let log = lab.home().join("logs").join("mcp").join("mock.log");
    assert!(
        notices[0].contains(&log.display().to_string()),
        "{}",
        notices[0]
    );
    assert!(lab.log("mock").contains("refusing to start"));
}

#[tokio::test]
async fn a_server_that_does_not_answer_is_ended_at_the_start_up_limit() {
    let mut lab = Lab::new();
    let pid_file = lab.path("slow.pid");
    let server = stdio_server(
        "mock",
        &[
            ("PI_MCP_TEST_START_DELAY", "120"),
            ("PI_MCP_TEST_PID_FILE", pid_file.to_str().unwrap()),
        ],
    );
    let started = Instant::now();

    let manager = lab
        .start_with(vec![server], settings(1.0, 30.0), true)
        .await;

    let mock = connection(&manager, "mock");
    assert_eq!(mock.state(), State::Failed);
    assert_eq!(mock.error().unwrap(), "it did not answer within 1 s");
    assert!(started.elapsed() < Duration::from_secs(15));
    let _pid = read_pid(&pid_file).await;
    #[cfg(unix)]
    wait_gone(_pid).await; // the child does not stay behind
    assert!(lab.notices()[0].contains("did not answer within 1 s"));
}

#[tokio::test]
async fn one_server_that_fails_does_not_stop_the_others() {
    let mut lab = Lab::new();
    let manager = lab
        .start(vec![
            stdio_server("good", &[]),
            command_server("bad", "no-such-cmd"),
        ])
        .await;

    assert_eq!(state(&manager, "good"), State::Ready);
    assert_eq!(state(&manager, "bad"), State::Failed);
    assert_eq!(
        text(&manager, "mcp__good__echo", json!({"text": "x"})).await,
        "echo: x"
    );
}

#[tokio::test]
async fn a_server_that_did_not_come_back_is_tried_again_by_the_next_call() {
    let mut lab = Lab::new();
    let need = lab.path("need.flag");
    std::fs::write(&need, "here").unwrap();
    let manager = lab
        .start(vec![stdio_server(
            "mock",
            &[("PI_MCP_TEST_NEED_FILE", need.to_str().unwrap())],
        )])
        .await;
    std::fs::remove_file(&need).unwrap();
    manager.command("reconnect mock").await; // the server does not start any more
    assert_eq!(state(&manager, "mock"), State::Failed);
    std::fs::write(&need, "here").unwrap(); // the cause is gone

    assert_eq!(
        text(&manager, "mcp__mock__echo", json!({"text": "x"})).await,
        "echo: x"
    );

    assert_eq!(state(&manager, "mock"), State::Ready);
}

#[tokio::test]
async fn a_failed_server_can_be_connected_again_when_the_cause_is_gone() {
    let mut lab = Lab::new();
    let need = lab.path("need.flag");
    let manager = lab
        .start(vec![stdio_server(
            "mock",
            &[("PI_MCP_TEST_NEED_FILE", need.to_str().unwrap())],
        )])
        .await;
    assert_eq!(state(&manager, "mock"), State::Failed);

    std::fs::write(&need, "here").unwrap();
    let answer = manager.command("reconnect mock").await;

    assert!(answer.starts_with("- mock: stdio ("), "{answer}");
    assert!(
        answer.contains(&format!("ready, {} tools", TOOLS.len())),
        "{answer}"
    );
    assert_eq!(
        text(&manager, "mcp__mock__echo", json!({"text": "x"})).await,
        "echo: x"
    );
}

#[tokio::test]
async fn a_second_failure_of_the_same_server_is_not_told_again() {
    let mut lab = Lab::new();
    let manager = lab
        .start(vec![command_server("ghost", "no-such-command-pi-mcp")])
        .await;

    let answer = manager.command("reconnect ghost").await;

    assert!(answer.contains("failed"), "{answer}");
    assert_eq!(lab.notices().len(), 1);
}

#[tokio::test]
async fn the_error_of_the_server_does_not_show_a_secret() {
    let mut lab = Lab::new();
    let mut evil = stdio_server("evil", &[("API_KEY", "sk-secret-key-123")]);
    evil.args = vec![
        "--init-error".into(),
        "bad key sk-secret-key-123 given".into(),
    ];
    let manager = lab.start(vec![evil]).await;

    let evil = connection(&manager, "evil");
    assert_eq!(evil.state(), State::Failed);
    assert!(evil.error().unwrap().contains("bad key *** given"));
    assert!(!lab.notices().join(" ").contains("sk-secret-key-123"));
    assert!(!manager.status().await.contains("sk-secret-key-123"));
}

// -- a server that stops while the session runs ------------------------------------------------

#[tokio::test]
async fn a_server_that_ends_during_a_call_is_reported_to_the_model() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    let error = call(&manager, "mcp__mock__crash", json!({}))
        .await
        .unwrap_err();

    assert!(
        error.contains("\"mock\" stopped while the tool ran"),
        "{error}"
    );
    assert_eq!(state(&manager, "mock"), State::Dead);
}

#[tokio::test]
async fn the_next_call_connects_the_server_again() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;
    let first = server_pid(&manager, "mcp__mock__pid").await;
    assert!(call(&manager, "mcp__mock__crash", json!({})).await.is_err());

    assert_eq!(
        text(&manager, "mcp__mock__echo", json!({"text": "back"})).await,
        "echo: back"
    );

    assert_eq!(state(&manager, "mock"), State::Ready);
    assert_ne!(server_pid(&manager, "mcp__mock__pid").await, first);
    // every tool once, and under the same name as before (a repeat would be "..._2")
    assert_eq!(manager.tools().len(), TOOLS.len());
}

#[cfg(unix)]
#[tokio::test]
async fn a_request_that_was_not_sent_goes_out_again_after_the_reconnect() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;
    let first = server_pid(&manager, "mcp__mock__pid").await;
    kill_pid(first);
    wait_gone(first).await;
    tokio::time::sleep(Duration::from_secs(1)).await;

    assert_eq!(
        text(&manager, "mcp__mock__echo", json!({"text": "again"})).await,
        "echo: again"
    );

    assert_eq!(state(&manager, "mock"), State::Ready);
    assert_ne!(server_pid(&manager, "mcp__mock__pid").await, first);
}

#[cfg(unix)]
#[tokio::test]
async fn calls_that_wait_for_a_reconnect_make_one_and_not_one_each() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;
    let first = server_pid(&manager, "mcp__mock__pid").await;
    kill_pid(first);
    wait_gone(first).await;
    tokio::time::sleep(Duration::from_secs(1)).await;

    let answers = futures::future::join_all(
        (0..3).map(|i| text(&manager, "mcp__mock__echo", json!({"text": i.to_string()}))),
    )
    .await;

    assert_eq!(answers, ["echo: 0", "echo: 1", "echo: 2"]);
    assert_eq!(lab.log("mock").matches(" start ---").count(), 2); // the first start, and one reconnect
}

#[tokio::test]
async fn a_server_that_keeps_dying_is_not_started_again_and_again() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;
    // The first call ends the server; each of the next three connects it first.
    for _ in 0..4 {
        let error = call(&manager, "mcp__mock__crash", json!({}))
            .await
            .unwrap_err();
        assert!(error.contains("stopped while the tool ran"), "{error}");
    }

    let error = call(&manager, "mcp__mock__echo", json!({"text": "no"}))
        .await
        .unwrap_err();

    assert_eq!(
        error,
        "MCP server \"mock\" stopped and cannot reconnect by itself. Use /mcp reconnect mock."
    );
    assert!(
        lab.notices()
            .iter()
            .any(|n| n.contains("cannot reconnect by itself"))
    );
    let answer = manager.command("reconnect mock").await; // the user can always
    assert!(answer.contains("ready"), "{answer}");
    assert_eq!(
        text(&manager, "mcp__mock__echo", json!({"text": "yes"})).await,
        "echo: yes"
    );
}

#[tokio::test]
async fn calls_that_work_give_the_reconnects_back() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;
    for _ in 0..4 {
        // more than the limit of three: each stop after a good call is new
        let error = call(&manager, "mcp__mock__crash", json!({}))
            .await
            .unwrap_err();
        assert!(error.contains("stopped while the tool ran"), "{error}");
        assert_eq!(
            text(&manager, "mcp__mock__echo", json!({"text": "ok"})).await,
            "echo: ok"
        );
    }

    assert_eq!(state(&manager, "mock"), State::Ready);
    assert!(!lab.notices().iter().any(|n| n.contains("cannot reconnect")));
}

#[tokio::test]
async fn a_reconnect_by_the_user_gives_the_calls_their_reconnects_back() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;
    for _ in 0..4 {
        // uses all the reconnects
        assert!(call(&manager, "mcp__mock__crash", json!({})).await.is_err());
    }
    manager.command("reconnect mock").await;

    let error = call(&manager, "mcp__mock__crash", json!({}))
        .await
        .unwrap_err();
    assert!(error.contains("stopped while the tool ran"), "{error}");

    assert_eq!(
        text(&manager, "mcp__mock__echo", json!({"text": "ok"})).await,
        "echo: ok"
    );
}

#[tokio::test]
async fn a_server_that_cannot_come_back_tells_the_model() {
    let mut lab = Lab::new();
    let need = lab.path("need.flag");
    std::fs::write(&need, "here").unwrap();
    let manager = lab
        .start(vec![stdio_server(
            "mock",
            &[("PI_MCP_TEST_NEED_FILE", need.to_str().unwrap())],
        )])
        .await;
    assert!(call(&manager, "mcp__mock__crash", json!({})).await.is_err());
    std::fs::remove_file(&need).unwrap();

    let error = call(&manager, "mcp__mock__echo", json!({"text": "x"}))
        .await
        .unwrap_err();

    assert!(
        error.starts_with("MCP server \"mock\" stopped and did not come back: ")
            && error.ends_with("Use /mcp reconnect mock."),
        "{error}"
    );
    assert_eq!(state(&manager, "mock"), State::Failed);
}

#[tokio::test]
async fn a_call_that_waits_does_not_wait_for_the_time_limit_when_the_connection_ends() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await; // the time limit of a call is 30 s here
    let mock = connection(&manager, "mock");
    let call = call(&manager, "mcp__mock__slow", json!({"seconds": 25}));
    let end = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        mock.mark_dead("the test ended it".into()); // the task ends the connection
        Instant::now()
    };

    let (result, ended) =
        tokio::time::timeout(Duration::from_secs(15), async { tokio::join!(call, end) })
            .await
            .expect("the call waited");

    let error = result.unwrap_err();
    assert!(
        error.contains("\"mock\" stopped while the tool ran"),
        "{error}"
    );
    assert!(ended.elapsed() < Duration::from_secs(10));
}

#[cfg(unix)]
#[tokio::test]
async fn status_finds_a_server_that_is_gone() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;
    let pid = server_pid(&manager, "mcp__mock__pid").await;
    kill_pid(pid);
    wait_gone(pid).await;
    tokio::time::sleep(Duration::from_secs(1)).await;

    let status = manager.status().await;

    assert_eq!(state(&manager, "mock"), State::Dead);
    assert!(
        status.contains("- mock: stdio (") && status.contains("stopped:"),
        "{status}"
    );
    assert!(
        status.contains("The next tool call connects it again"),
        "{status}"
    );
}

#[tokio::test]
async fn status_does_not_call_a_busy_server_dead() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;
    let busy = call(&manager, "mcp__mock__slow", json!({"seconds": 2}));
    let look = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        manager.status().await
    };

    let (done, status) = tokio::join!(busy, look);

    assert!(
        status.contains(&format!("ready, {} tools", TOOLS.len())),
        "{status}"
    );
    assert_eq!(state(&manager, "mock"), State::Ready);
    assert!(done.is_ok());
}

#[tokio::test]
async fn reconnect_restarts_a_server_that_is_fine() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;
    let first = server_pid(&manager, "mcp__mock__pid").await;

    let answer = manager.command("reconnect mock").await;

    assert!(answer.contains("ready"), "{answer}");
    assert_ne!(server_pid(&manager, "mcp__mock__pid").await, first);
    #[cfg(unix)]
    wait_gone(first).await; // the old process did not stay behind
}

// -- the end of the session --------------------------------------------------------------------

#[tokio::test]
async fn closing_ends_the_server_process() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;
    let _pid = server_pid(&manager, "mcp__mock__pid").await;

    manager.close().await;

    #[cfg(unix)]
    wait_gone(_pid).await;
    assert_eq!(state(&manager, "mock"), State::Closed);
}

#[tokio::test]
async fn closing_while_a_server_still_starts_ends_it_too() {
    let mut lab = Lab::new();
    let pid_file = lab.path("late.pid");
    let server = stdio_server(
        "mock",
        &[
            ("PI_MCP_TEST_START_DELAY", "120"),
            ("PI_MCP_TEST_PID_FILE", pid_file.to_str().unwrap()),
        ],
    );
    let manager = lab.start_with(vec![server], standard(), false).await;
    let _pid = read_pid(&pid_file).await;
    let started = Instant::now();

    manager.close().await;

    assert!(started.elapsed() < Duration::from_secs(20));
    #[cfg(unix)]
    wait_gone(_pid).await;
    assert_eq!(state(&manager, "mock"), State::Closed);
}

#[tokio::test]
async fn closing_twice_does_no_harm_and_a_call_after_the_end_is_refused() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    manager.close().await;
    manager.close().await;

    assert_eq!(state(&manager, "mock"), State::Closed);
    let error = call(&manager, "mcp__mock__echo", json!({"text": "x"}))
        .await
        .unwrap_err();
    assert_eq!(error, "MCP server \"mock\" is closed.");
}

#[tokio::test]
async fn closing_at_once_after_the_start_leaves_nothing_behind() {
    let mut lab = Lab::new();
    let manager = lab.start_with(vec![mock()], standard(), false).await;

    manager.close().await; // at once: the task may be anywhere in its start

    assert_eq!(state(&manager, "mock"), State::Closed);
}

// -- what a server gets and where its words go -------------------------------------------------

#[tokio::test]
async fn the_environment_of_this_process_does_not_reach_the_server() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    let names = text(&manager, "mcp__mock__env_names", json!({})).await;
    let names: Vec<&str> = names.split('\n').collect();

    // cargo gives the tests variables of its own; none of them is in the default list
    for (name, _) in std::env::vars() {
        if name.starts_with("CARGO") {
            assert!(!names.contains(&name.as_str()), "{name} reached the server");
        }
    }
    assert_eq!(
        text(
            &manager,
            "mcp__mock__env_value",
            json!({"name": "CARGO_PKG_NAME"})
        )
        .await,
        "<unset>"
    );
}

#[tokio::test]
async fn the_env_of_the_client_arrives_as_it_is_without_expansion() {
    let mut lab = Lab::new();
    let manager = lab
        .start(vec![stdio_server(
            "mock",
            &[("MY_TOKEN", "${HOME}/tok"), ("PLAIN", "abc")],
        )])
        .await;

    assert_eq!(
        text(
            &manager,
            "mcp__mock__env_value",
            json!({"name": "MY_TOKEN"})
        )
        .await,
        "${HOME}/tok"
    );
    assert_eq!(
        text(&manager, "mcp__mock__env_value", json!({"name": "PLAIN"})).await,
        "abc"
    );
}

#[tokio::test]
async fn what_the_server_writes_to_stderr_goes_to_its_log() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    text(&manager, "mcp__mock__noisy", json!({})).await;

    until(|| lab.log("mock").contains("a line on stderr")).await;
}

#[tokio::test]
async fn a_token_in_an_error_of_the_tool_is_masked() {
    let token = "tok-abcdef-123456";
    let mut lab = Lab::new();
    let manager = lab
        .start(vec![stdio_server("mock", &[("API_TOKEN", token)])])
        .await;

    let error = call(
        &manager,
        "mcp__mock__fail",
        json!({"message": format!("the token {token} was refused")}),
    )
    .await
    .unwrap_err();

    assert!(!error.contains(token));
    assert!(error.contains("the token *** was refused"), "{error}");
}

// -- the turn barrier --------------------------------------------------------------------------

fn slow_server(lab: &Lab, seconds: &str) -> zycode_mcp::ClientMcpServer {
    let pid_file = lab.path("s.pid");
    stdio_server(
        "mock",
        &[
            ("PI_MCP_TEST_START_DELAY", seconds),
            ("PI_MCP_TEST_PID_FILE", pid_file.to_str().unwrap()),
        ],
    )
}

#[tokio::test]
async fn the_barrier_waits_for_a_server_that_starts_quickly() {
    let mut lab = Lab::new();
    let manager = lab.start_with(vec![mock()], standard(), false).await;

    manager.wait_started().await;

    assert_eq!(state(&manager, "mock"), State::Ready);
    assert!(names(&manager).contains(&"mcp__mock__echo".into()));
    assert!(lab.notices().is_empty());
}

#[tokio::test]
async fn the_barrier_returns_at_once_when_nothing_is_starting() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![mock()]).await;

    tokio::time::timeout(Duration::from_millis(500), manager.wait_started())
        .await
        .unwrap();
}

#[tokio::test]
async fn the_barrier_gives_up_on_a_slow_server_and_says_so_once() {
    let mut lab = Lab::new();
    let quick = zycode_mcp::Settings {
        barrier_wait: Duration::from_millis(300),
        ..standard()
    };
    let server = slow_server(&lab, "2");
    let manager = lab.start_with(vec![server], quick, false).await;

    manager.wait_started().await;
    assert_eq!(state(&manager, "mock"), State::Starting);
    assert_eq!(
        lab.notices(),
        ["MCP server \"mock\" is still starting. Its tools join in a later turn."]
    );

    let started = Instant::now();
    manager.wait_started().await; // a later turn: no waiting again
    assert!(started.elapsed() < Duration::from_millis(200));
    assert_eq!(lab.notices().len(), 1);

    settled(&manager).await; // the server goes on, and its tools join
    assert!(names(&manager).contains(&"mcp__mock__echo".into()));
}

#[tokio::test]
async fn cancelling_the_wait_does_not_stop_the_server() {
    let mut lab = Lab::new();
    let server = slow_server(&lab, "2");
    let manager = lab.start_with(vec![server], standard(), false).await;

    let waited = tokio::time::timeout(Duration::from_millis(300), manager.wait_started()).await;
    assert!(waited.is_err());

    settled(&manager).await;
    assert_eq!(state(&manager, "mock"), State::Ready);
}

// -- /mcp --------------------------------------------------------------------------------------

#[tokio::test]
async fn the_command_lists_the_servers_and_answers_what_it_does_not_know() {
    let mut lab = Lab::new();
    let manager = lab
        .start(vec![
            stdio_server("mock", &[]),
            command_server("ghost", "no-such-command-pi-mcp"),
        ])
        .await;

    let status = manager.command("").await;
    let lines: Vec<&str> = status.lines().collect();
    assert_eq!(lines[0], "MCP servers (2):");
    assert!(
        lines[1].starts_with("- mock: stdio (zycode-mcp-test-server"),
        "{status}"
    );
    assert!(
        lines[1].ends_with(&format!("), ready, {} tools", TOOLS.len())),
        "{status}"
    );
    assert!(
        lines[2].starts_with(
            "- ghost: stdio (no-such-command-pi-mcp), failed: command not found: \"no-such-command-pi-mcp\". Check that it is on PATH. (log: "
        ),
        "{status}"
    );
    assert_eq!(
        manager.command("stop").await,
        "Use /mcp to see the servers, or /mcp reconnect <name> to connect one again."
    );
    assert_eq!(
        manager.command("reconnect").await,
        "Use /mcp reconnect <name>."
    );
    assert_eq!(
        manager.command("reconnect  nobody  here").await,
        "No MCP server is named \"nobody here\". The servers are: mock, ghost."
    );
}

#[tokio::test]
async fn without_servers_the_command_says_so() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![]).await;

    assert_eq!(manager.command("").await, NO_SERVERS);
    assert_eq!(
        manager.command("reconnect x").await,
        "No MCP server is named \"x\". The servers are: none."
    );
    tokio::time::timeout(Duration::from_millis(100), manager.wait_started())
        .await
        .unwrap();
    manager.close().await;
}
