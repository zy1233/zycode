#![cfg_attr(rustfmt, rustfmt::skip)]
    use super::*;

    /// The permission prompt must surface the payload an MCP call would
    /// send — both `UseTool` (meta-dispatch) and `MCPTool` (natively
    /// registered) raw_input shapes.
    #[test]
    fn mcp_args_lines_extracts_planned_tool_input() {
        for variant in ["UseTool", "MCPTool"] {
            let req = permission_req_with_raw_input(Some(serde_json::json!({
                "variant": variant,
                "tool_name": "jira__AddjiraComment",
                "tool_input": {"issue": "ABC-123", "body": "hello"},
            })));
            let lines = mcp_args_lines(&req);
            let joined = lines.join("\n");
            assert!(
                joined.contains("\"issue\": \"ABC-123\""),
                "{variant}: {joined}"
            );
            assert!(
                joined.contains("\"body\": \"hello\""),
                "{variant}: {joined}"
            );
        }
    }

    /// Non-MCP raw_input (bash, edit, gateway `{command}` shapes) must not
    /// grow a JSON dump — those prompts have dedicated displays.
    #[test]
    fn mcp_args_lines_empty_for_non_mcp_shapes() {
        for raw in [
            None,
            Some(serde_json::json!({"variant": "Bash", "command": "ls", "description": "d"})),
            Some(serde_json::json!({"command": "rm -rf /"})),
            Some(serde_json::json!({"file_path": "/tmp/x"})),
            Some(serde_json::json!("not-an-object")),
        ] {
            let req = permission_req_with_raw_input(raw.clone());
            assert!(
                mcp_args_lines(&req).is_empty(),
                "expected empty for {raw:?}"
            );
        }
    }

    /// A `tool_input` that is missing or JSON null renders nothing rather
    /// than a misleading `null`.
    #[test]
    fn mcp_args_lines_empty_for_missing_or_null_input() {
        for raw in [
            serde_json::json!({"variant": "UseTool", "tool_name": "t"}),
            serde_json::json!({"variant": "UseTool", "tool_name": "t", "tool_input": null}),
        ] {
            let req = permission_req_with_raw_input(Some(raw));
            assert!(mcp_args_lines(&req).is_empty());
        }
    }

    /// A pathological single-line value (e.g. an embedded base64 blob) is
    /// elided at `MCP_ARGS_MAX_LINE_CHARS` so per-frame wrap cost stays
    /// bounded. Uses a multi-byte char to pin char (not byte) slicing.
    #[test]
    fn mcp_args_lines_caps_line_length() {
        let req = permission_req_with_raw_input(Some(serde_json::json!({
            "variant": "UseTool",
            "tool_name": "t",
            "tool_input": {"blob": "é".repeat(MCP_ARGS_MAX_LINE_CHARS * 2)},
        })));
        let lines = mcp_args_lines(&req);
        let long = lines
            .iter()
            .find(|l| l.contains("é"))
            .expect("blob line present");
        assert_eq!(long.chars().count(), MCP_ARGS_MAX_LINE_CHARS + 1);
        assert!(long.ends_with('…'));
    }

    /// Pathologically large payloads are capped in storage with an explicit
    /// hidden-line count (the overlay clips further at render time).
    #[test]
    fn mcp_args_lines_caps_stored_lines() {
        let big: serde_json::Map<String, serde_json::Value> = (0..MCP_ARGS_MAX_LINES + 50)
            .map(|i| (format!("k{i:04}"), serde_json::Value::from(i)))
            .collect();
        let req = permission_req_with_raw_input(Some(serde_json::json!({
            "variant": "UseTool",
            "tool_name": "t",
            "tool_input": big,
        })));
        let lines = mcp_args_lines(&req);
        assert_eq!(lines.len(), MCP_ARGS_MAX_LINES + 1);
        let last = lines.last().unwrap();
        assert!(
            last.starts_with("… (+") && last.ends_with(" more lines)"),
            "unexpected tail: {last}"
        );
    }

    /// A question in `app` as an agent sends it. The agent waits for the answer until the
    /// receiver goes.
    fn ask(
        app: &mut AppView,
        session: &str,
        call: &str,
    ) -> tokio::sync::oneshot::Receiver<pi_acp_lib::AcpResult<acp::RequestPermissionResponse>> {
        let (response_tx, answered) = tokio::sync::oneshot::channel();
        let request = acp::RequestPermissionRequest::new(
            acp::SessionId::new(session),
            acp::ToolCallUpdate::new(
                acp::ToolCallId::new(call),
                acp::ToolCallUpdateFields::default(),
            ),
            vec![acp::PermissionOption::new(
                acp::PermissionOptionId::new("allow-once"),
                "Allow once",
                acp::PermissionOptionKind::AllowOnce,
            )],
        );
        assert!(handle_permission_request(pi_acp_lib::AcpArgs { request, response_tx }, app));
        answered
    }

    fn withdrawn(session: &str) -> acp::ExtNotification {
        let params = serde_json::json!({ "sessionId": session });
        let raw = serde_json::value::to_raw_value(&params).unwrap();
        acp::ExtNotification::new(crate::backend::daemon::QUESTIONS_WITHDRAWN, raw.into())
    }

    fn asked(app: &AppView) -> Vec<String> {
        app.agents[&AgentId(0)]
            .permission_queue
            .iter()
            .map(|q| q.request.request.tool_call.tool_call_id.0.to_string())
            .collect()
    }

    /// `zypi attach`: another client answered. The question goes, and the user has the draft
    /// back that the question put aside.
    #[test]
    fn a_question_that_nobody_waits_for_goes_and_the_draft_comes_back() {
        let mut app = make_app_with_agent("s-w");
        app.agents.get_mut(&AgentId(0)).unwrap().prompt.set_text("my draft");
        let first = ask(&mut app, "s-w", "call-1");
        let second = ask(&mut app, "s-w", "call-2");
        assert_eq!(asked(&app), ["call-1", "call-2"]);

        // Another session's questions are not this view's, and an open question stays.
        assert!(!handle_ext_notification(&withdrawn("s-other"), &mut app));
        assert!(!handle_ext_notification(&withdrawn("s-w"), &mut app));
        assert_eq!(asked(&app), ["call-1", "call-2"]);

        drop(first);
        assert!(handle_ext_notification(&withdrawn("s-w"), &mut app));
        assert_eq!(asked(&app), ["call-2"]);
        assert_eq!(app.agents[&AgentId(0)].prompt.text(), "");

        drop(second);
        assert!(handle_ext_notification(&withdrawn("s-w"), &mut app));
        assert!(asked(&app).is_empty());
        assert_eq!(app.agents[&AgentId(0)].prompt.text(), "my draft");
    }

    /// `zypi attach` rebuilds the view from the state of the session, and asks only what the pager
    /// does not have. So an open question must stay, with what the user typed for it.
    #[test]
    fn a_question_stays_when_the_view_is_rebuilt() {
        use crate::backend::in_process::{RESYNC_BEGIN, RESYNC_END};
        let mut app = make_app_with_agent("s-w");
        let _open = ask(&mut app, "s-w", "call-1");
        app.agents.get_mut(&AgentId(0)).unwrap().prompt.set_text("use the other");

        for (method, running) in [(RESYNC_BEGIN, true), (RESYNC_END, true)] {
            let params = serde_json::json!({"sessionId": "s-w", "running": running});
            let raw = serde_json::value::to_raw_value(&params).unwrap();
            let notification = acp::ExtNotification::new(method, raw.into());
            assert!(handle_ext_notification(&notification, &mut app));
        }

        assert_eq!(asked(&app), ["call-1"]);
        assert_eq!(app.agents[&AgentId(0)].prompt.text(), "use the other");
    }

    /// The user types an answer to the first question while the second one goes.
    #[test]
    fn a_question_behind_the_first_goes_without_touching_what_the_user_types() {
        use crate::views::permission_view::PermissionFocus;
        let mut app = make_app_with_agent("s-w");
        let _first = ask(&mut app, "s-w", "call-1");
        let second = ask(&mut app, "s-w", "call-2");
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.permission_queue.front_mut().unwrap().focus = PermissionFocus::FollowupInput;
        agent.prompt.set_text("use the other");

        drop(second);
        assert!(handle_ext_notification(&withdrawn("s-w"), &mut app));

        assert_eq!(asked(&app), ["call-1"]);
        let agent = &app.agents[&AgentId(0)];
        assert_eq!(agent.prompt.text(), "use the other");
        assert_eq!(agent.permission_queue[0].focus, PermissionFocus::FollowupInput);
    }

    /// Manual recap with an uncommitted in-flight spinner: filled in place
    /// (no second block), animation stopped.
    #[test]
    fn recap_fills_uncommitted_spinner_in_place() {
        let mut agent = make_agent(Some("s1"));
        let spinner = agent
            .scrollback
            .push(crate::scrollback::entry::ScrollbackEntry::running(
                recap_block(""),
            ));
        agent.pending_recap_entry = Some(spinner);

        apply_recap_block(&mut agent, false, recap_block("THE RECAP"));

        assert_eq!(agent.scrollback.len(), 1, "filled in place, not appended");
        let entry = agent.scrollback.get_by_id(spinner).expect("entry kept");
        assert!(!entry.is_running, "spinner animation stopped");
        assert!(agent.pending_recap_entry.is_none());
    }

    /// Regression (minimal mode): the spinner was already committed into
    /// native scrollback (print-once) — an in-place fill would never reach the
    /// terminal. The stale committed entry is dropped from state and the recap
    /// appended as a fresh (uncommitted) block so the commit pass prints it.
    #[test]
    fn recap_reprints_fresh_block_when_spinner_already_committed() {
        let mut agent = make_agent(Some("s1"));
        let spinner = agent
            .scrollback
            .push(crate::scrollback::entry::ScrollbackEntry::running(
                recap_block(""),
            ));
        agent.pending_recap_entry = Some(spinner);
        // The minimal idle commit pass consumed the spinner.
        agent.scrollback.finish_running(spinner);
        agent.scrollback.mark_committed(0);
        agent.scrollback.set_commit_scan_cursor(1);
        assert!(agent.scrollback.is_committed(spinner));

        apply_recap_block(&mut agent, false, recap_block("THE RECAP"));

        assert_eq!(
            agent.scrollback.len(),
            1,
            "stale committed spinner dropped, fresh block appended"
        );
        let fresh = agent.scrollback.get(0).expect("fresh block");
        assert_ne!(fresh.id, spinner, "a NEW entry, not the committed one");
        assert!(
            !agent.scrollback.is_committed(fresh.id),
            "fresh block is uncommitted so the commit pass will print it"
        );
    }

    /// An automatic recap never consumes the manual loading slot — it always
    /// appends its own block and leaves the pending spinner alone.
    #[test]
    fn auto_recap_appends_and_leaves_manual_spinner_pending() {
        let mut agent = make_agent(Some("s1"));
        let spinner = agent
            .scrollback
            .push(crate::scrollback::entry::ScrollbackEntry::running(
                recap_block(""),
            ));
        agent.pending_recap_entry = Some(spinner);

        apply_recap_block(&mut agent, true, recap_block("AUTO RECAP"));

        assert_eq!(agent.scrollback.len(), 2, "auto recap appended");
        assert_eq!(agent.pending_recap_entry, Some(spinner));
    }

    #[test]
    fn late_auto_recap_dropped_when_agent_not_idle() {
        let idle = make_agent(Some("s1"));
        let mut busy = make_agent(Some("s1"));
        busy.session.state = crate::app::agent::AgentState::TurnRunning;

        assert!(should_drop_late_auto_recap(true, false, &busy));
        assert!(
            !should_drop_late_auto_recap(true, false, &idle),
            "idle agent: show auto recap"
        );
        assert!(
            !should_drop_late_auto_recap(false, false, &busy),
            "manual /recap always shown"
        );
        assert!(
            !should_drop_late_auto_recap(true, true, &busy),
            "history replay rebuilds scrollback even mid-turn"
        );
    }

    #[test]
    fn duplicate_live_auto_recap_dropped_after_existing_recap() {
        let mut agent = make_agent(Some("s1"));
        agent.scrollback.push_block(recap_block("first"));
        assert!(should_drop_duplicate_auto_recap(
            true,
            false,
            &agent.scrollback
        ));
        assert!(
            !should_drop_duplicate_auto_recap(true, true, &agent.scrollback),
            "replay must still paint stored recaps"
        );
        assert!(
            !should_drop_duplicate_auto_recap(false, false, &agent.scrollback),
            "manual /recap still allowed"
        );
    }

    #[test]
    fn duplicate_auto_recap_allowed_after_new_user_prompt() {
        let mut agent = make_agent(Some("s1"));
        agent.scrollback.push_block(recap_block("old"));
        agent
            .scrollback
            .push_block(crate::scrollback::block::RenderBlock::user_prompt(
                "next question",
            ));
        assert!(
            !should_drop_duplicate_auto_recap(true, false, &agent.scrollback),
            "new user turn re-arms auto recap"
        );
    }

    #[test]
    fn enqueue_while_scrollback_steals_focus_to_prompt() {
        use crate::app::agent_view::AgentPane;

        let mut app = make_app_with_agent("sess-1");
        app.agents
            .get_mut(&AgentId(0))
            .unwrap()
            .set_active_pane(AgentPane::Scrollback, true);

        let (msg, _rx) = make_permission_message("sess-1");
        handle(msg, &mut app);

        let agent = &app.agents[&AgentId(0)];
        assert_eq!(agent.permission_queue.len(), 1);
        assert_eq!(agent.active_pane, AgentPane::Prompt);
        assert_eq!(agent.permission_stashed_pane, Some(AgentPane::Scrollback));
    }

    #[test]
    fn enqueue_while_prompt_does_not_stash_pane() {
        use crate::app::agent_view::AgentPane;

        let mut app = make_app_with_agent("sess-1");
        app.agents
            .get_mut(&AgentId(0))
            .unwrap()
            .set_active_pane(AgentPane::Prompt, true);

        let (msg, _rx) = make_permission_message("sess-1");
        handle(msg, &mut app);

        let agent = &app.agents[&AgentId(0)];
        assert_eq!(agent.permission_queue.len(), 1);
        assert_eq!(agent.active_pane, AgentPane::Prompt);
        assert!(agent.permission_stashed_pane.is_none());
    }

    #[test]
    fn enqueue_while_queue_does_not_steal() {
        use crate::app::agent_view::AgentPane;

        let mut app = make_app_with_agent("sess-1");
        app.agents
            .get_mut(&AgentId(0))
            .unwrap()
            .set_active_pane(AgentPane::Queue, true);

        let (msg, _rx) = make_permission_message("sess-1");
        handle(msg, &mut app);

        let agent = &app.agents[&AgentId(0)];
        assert_eq!(agent.permission_queue.len(), 1);
        assert_eq!(agent.active_pane, AgentPane::Queue);
        assert!(agent.permission_stashed_pane.is_none());
    }

    #[test]
    fn second_enqueue_does_not_resteal_if_user_returned_to_scrollback() {
        use crate::app::agent_view::AgentPane;

        let mut app = make_app_with_agent("sess-1");
        app.agents
            .get_mut(&AgentId(0))
            .unwrap()
            .set_active_pane(AgentPane::Scrollback, true);

        let (msg1, _rx1) = make_permission_message("sess-1");
        handle(msg1, &mut app);
        app.agents
            .get_mut(&AgentId(0))
            .unwrap()
            .set_active_pane(AgentPane::Scrollback, true);

        let (msg2, _rx2) = make_permission_message("sess-1");
        handle(msg2, &mut app);

        let agent = &app.agents[&AgentId(0)];
        assert_eq!(agent.permission_queue.len(), 2);
        assert_eq!(agent.active_pane, AgentPane::Scrollback);
        assert_eq!(agent.permission_stashed_pane, Some(AgentPane::Scrollback));
    }

    #[test]
    fn enqueue_while_scrollback_then_select_restores_scrollback() {
        use crate::app::actions::Action;
        use crate::app::agent_view::AgentPane;
        use crate::app::dispatch::dispatch;
        use std::sync::Arc;

        let mut app = make_app_with_agent("sess-1");
        app.agents
            .get_mut(&AgentId(0))
            .unwrap()
            .set_active_pane(AgentPane::Scrollback, true);

        let (msg, _rx) = make_permission_message("sess-1");
        handle(msg, &mut app);
        {
            let agent = &app.agents[&AgentId(0)];
            assert_eq!(agent.active_pane, AgentPane::Prompt);
            assert_eq!(agent.permission_stashed_pane, Some(AgentPane::Scrollback));
        }

        let _ = dispatch(
            Action::PermissionSelect(acp::PermissionOptionId::new(Arc::from("allow-once"))),
            &mut app,
        );

        let agent = &app.agents[&AgentId(0)];
        assert!(agent.permission_queue.is_empty());
        assert_eq!(agent.active_pane, AgentPane::Scrollback);
        assert!(agent.permission_stashed_pane.is_none());
    }

