//! `task` and `advisor` of `pi-rust` over stdio, with a fake OpenAI-format model server: what
//! the sub-agent and the advisor send to the model, the permission questions, and the results.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

mod support;
use support::*;

/// One assistant message with these tool calls (name, arguments).
fn tool_calls(calls: &[(&str, Value)]) -> String {
    let deltas: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(index, (name, args))| {
            json!({"index": index, "id": format!("call_{index}"), "function": {"name": name, "arguments": args.to_string()}})
        })
        .collect();
    sse(&[
        json!({"choices": [{"delta": {"tool_calls": deltas}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ])
}

/// One prompt in a new session of `work`; every permission question is answered yes.
async fn run_prompt(
    bodies: Vec<String>,
    extra_toml: &str,
) -> (Client, tempfile::TempDir, Arc<Mutex<Vec<Value>>>) {
    let (url, requests) = fake_model(bodies).await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, "ask");
    if !extra_toml.is_empty() {
        let path = home.path().join("agent.toml");
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str(extra_toml);
        std::fs::write(&path, text).unwrap();
    }
    let work = home.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let mut client = Client::spawn(
        home.path(),
        json!({"outcome": "selected", "optionId": "allow-once"}),
    );
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    let result = client
        .call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": "go"}]}),
        )
        .await;
    assert_eq!(result["result"]["stopReason"], "end_turn");
    (client, home, requests)
}

fn questions(client: &Client) -> Vec<Value> {
    client
        .seen
        .iter()
        .filter(|m| m["method"] == "session/request_permission")
        .map(|m| m["params"]["toolCall"].clone())
        .collect()
}

/// Every string in `value`, in order.
fn collect_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|v| collect_strings(v, out)),
        Value::Object(map) => map.values().for_each(|v| collect_strings(v, out)),
        _ => {}
    }
}

fn tool_names(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .map(|t| t["function"]["name"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn a_task_runs_a_sub_agent_whose_calls_the_session_asks_about() {
    let (mut client, home, requests) = run_prompt(
        vec![
            tool_calls(&[(
                "task",
                json!({"description": "Write the note", "prompt": "Write note.txt with hi."}),
            )]),
            write_call("note.txt", "hi\n"),
            text_reply("I wrote note.txt."),
            text_reply("done"),
        ],
        "",
    )
    .await;
    let work = dunce::canonicalize(home.path().join("work")).unwrap();
    assert_eq!(
        std::fs::read_to_string(work.join("note.txt")).unwrap(),
        "hi\n"
    );

    // The session asks about `task`, then about the sub-agent's `write`, with where it runs.
    let asked = questions(&client);
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0]["title"], "task");
    assert_eq!(
        asked[1]["title"],
        format!("write (workflow sub-agent in {})", work.display())
    );
    assert!(
        asked[1]["toolCallId"]
            .as_str()
            .unwrap()
            .starts_with("subagent-"),
        "{}",
        asked[1]["toolCallId"]
    );

    // The client sees one tool call, `task`, with the sub-agent's answer.
    let starts = client.updates("tool_call");
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["title"], "task Write the note");
    let last = client.updates("tool_call_update").pop().unwrap();
    assert_eq!(last["status"], "completed");
    assert!(last.to_string().contains("I wrote note.txt."), "{last}");
    // X14: while the sub-agent runs, each update carries the card of the call.
    let cards: Vec<Value> = client
        .updates("tool_call_update")
        .iter()
        .filter(|u| u["status"] == "in_progress")
        .map(|u| u["_meta"]["pi/progress"].clone())
        .collect();
    assert_eq!(
        cards,
        [
            json!({"kind": "task", "description": "Write the note", "toolCalls": 1,
            "last": "write note.txt"})
        ]
    );

    // X15: the final update has the facts of the run.
    let facts = &last["_meta"]["pi/blocks"][0];
    assert_eq!(facts["kind"], "facts");
    assert_eq!(facts["title"], "Sub-agent");
    let labels: Vec<&str> = facts["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["label"].as_str())
        .collect();
    assert_eq!(labels[0], "Agent");
    assert!(labels.contains(&"Tool calls"), "{facts}");
    assert!(labels.contains(&"Tokens"), "{facts}");
    assert_eq!(labels.last(), Some(&"Time"));

    let requests = requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 4);
    // The session offers `task`, and its system prompt lists the definitions.
    assert!(tool_names(&requests[0]).contains(&"task".to_string()));
    let system = requests[0]["messages"][0]["content"].to_string();
    assert!(system.contains("Sub-agent definitions for the `agent` parameter of `task`"));
    // The sub-agent: the default system prompt, the job as its only user message, and the
    // coding tools without `task`.
    let sub = &requests[1];
    assert_eq!(
        sub["messages"][0]["content"].to_string(),
        "\"You are a helpful assistant.\""
    );
    assert!(
        sub["messages"][1]
            .to_string()
            .contains("Write note.txt with hi.")
    );
    assert_eq!(
        tool_names(sub),
        ["read", "bash", "edit", "write", "grep", "find", "ls"]
    );
    // The session's next request has the sub-agent's answer as the tool result.
    let result = requests[3]["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(result["role"], "tool");
    assert!(result.to_string().contains("I wrote note.txt."), "{result}");

    // X14 and X15 (Q3): a session that is opened again sends the facts of the run again.
    let session = client
        .seen
        .iter()
        .find_map(|m| m["params"]["sessionId"].as_str().map(str::to_owned))
        .unwrap();
    let before = client.updates("tool_call_update").len();
    let load = client
        .call(
            "session/load",
            json!({"sessionId": session, "cwd": work, "mcpServers": []}),
        )
        .await;
    assert!(load.get("error").is_none(), "{load}");
    let replayed = client.updates("tool_call_update").split_off(before);
    let facts = replayed
        .iter()
        .find(|u| u["_meta"]["isReplay"] == true && u["_meta"]["pi/blocks"].is_array())
        .expect("a replayed update with the blocks");
    assert_eq!(facts["_meta"]["pi/blocks"][0]["kind"], "facts");
    assert_eq!(facts["status"], "completed");
}

#[tokio::test]
async fn an_explore_task_has_only_the_tools_that_read() {
    let (client, _home, requests) = run_prompt(
        vec![
            tool_calls(&[(
                "task",
                json!({"description": "Look", "prompt": "List the files.", "agent": "explore"}),
            )]),
            text_reply("Nothing here."),
            text_reply("done"),
        ],
        "",
    )
    .await;
    assert_eq!(questions(&client).len(), 1);
    let requests = requests.lock().unwrap().clone();
    assert_eq!(tool_names(&requests[1]), ["read", "grep", "find", "ls"]);
    let last = client.updates("tool_call_update").pop().unwrap();
    assert!(last.to_string().contains("Nothing here."), "{last}");
}

#[tokio::test]
async fn the_advisor_is_off_until_the_config_names_a_model() {
    let (_client, _home, requests) = run_prompt(vec![text_reply("hello")], "").await;
    let requests = requests.lock().unwrap().clone();
    assert!(!tool_names(&requests[0]).contains(&"advisor".to_string()));
}

#[tokio::test]
async fn the_advisor_sees_the_conversation_as_text_and_the_turn_limit_holds() {
    let (client, _home, requests) = run_prompt(
        vec![
            tool_calls(&[
                ("advisor", json!({"question": "Is the plan right?"})),
                ("advisor", json!({"question": "And the second part?"})),
            ]),
            text_reply("The plan is right."),
            text_reply("done"),
        ],
        "[advisor]\nmodel = \"fake-model\"\nmax_calls_per_turn = 1\n",
    )
    .await;
    // No annotations: each call is a question in `ask` mode.
    let asked = questions(&client);
    assert_eq!(asked.len(), 2);
    assert!(asked.iter().all(|q| q["title"] == "advisor"));

    let requests = requests.lock().unwrap().clone();
    // One advisor call went out; the second one was refused by the limit.
    assert_eq!(requests.len(), 3);
    assert!(tool_names(&requests[0]).contains(&"advisor".to_string()));
    let advisor = &requests[1];
    assert!(tool_names(advisor).is_empty());
    let system = advisor["messages"][0]["content"].as_str().unwrap();
    assert!(system.starts_with("You are the advisor of a coding agent."));
    assert!(system.contains("<agent_system_prompt>"));
    let question = advisor["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .to_string();
    assert!(question.contains("<advisor_question>"), "{question}");
    // The advisor call that runs is not in its own context; the other call of the same
    // message has no result yet, so it stays, marked "running" (not "ok").
    let mut strings = Vec::new();
    collect_strings(&advisor["messages"], &mut strings);
    let text = strings.join("\n");
    assert_eq!(text.matches("[Tool call: advisor(").count(), 1, "{text}");
    assert!(text.contains("[Tool result: advisor (running)]"), "{text}");
    assert!(!text.contains("(ok)]"), "{text}");
    // The tool results of the session: the answer, and the refusal.
    let results: Vec<String> = requests[2]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(Value::to_string)
        .collect();
    assert_eq!(results.len(), 2);
    let joined = results.join("\n");
    assert!(joined.contains("The plan is right."), "{joined}");
    assert!(
        joined.contains("this turn already has 1 advisor calls"),
        "{joined}"
    );
}

#[tokio::test]
async fn swarm_and_task_follow_the_config() {
    // Off by default: `task` is offered, `swarm` is not.
    let (_client, _home, requests) = run_prompt(vec![text_reply("hello")], "").await;
    let names = tool_names(&requests.lock().unwrap()[0]);
    assert!(names.contains(&"task".to_string()) && !names.contains(&"swarm".to_string()));

    // The swarm row of the comparison: no `task`, `swarm` in every turn.
    let (_client, _home, requests) = run_prompt(
        vec![text_reply("hello")],
        "[task]\nenabled = false\n[swarm]\nenabled = true\n",
    )
    .await;
    let request = requests.lock().unwrap()[0].clone();
    let names = tool_names(&request);
    assert!(names.contains(&"swarm".to_string()) && !names.contains(&"task".to_string()));
    let system = request["messages"][0]["content"].to_string();
    assert!(
        system.contains("The `swarm` tool runs a job as a team"),
        "{system}"
    );
}

/// The text of the last user message of a request to the model.
fn last_user_text(request: &Value) -> String {
    let message = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "user")
        .unwrap()
        .clone();
    match &message["content"] {
        Value::String(text) => text.clone(),
        content => {
            let mut parts = Vec::new();
            collect_strings(content, &mut parts);
            parts.join("")
        }
    }
}

/// A new session of `work`; every permission question is answered yes.
async fn session_with(
    bodies: Vec<String>,
) -> (Client, String, tempfile::TempDir, Arc<Mutex<Vec<Value>>>) {
    let (url, requests) = fake_model(bodies).await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, "ask");
    let work = home.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let mut client = Client::spawn(
        home.path(),
        json!({"outcome": "selected", "optionId": "allow-once"}),
    );
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    (client, session, home, requests)
}

async fn say(client: &mut Client, session: &str, text: &str) {
    let result = client
        .call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]}),
        )
        .await;
    assert_eq!(result["result"]["stopReason"], "end_turn", "{text}");
}

const MODE_LINE: &str = "The user turned on swarm mode for this session.";

#[tokio::test]
async fn slash_swarm_turns_swarm_mode_on_for_the_session() {
    // `test_slash_swarm_turns_swarm_mode_on_for_the_session` of `pi-python`: no `[swarm]` table.
    let (mut client, session, _home, requests) = session_with(vec![
        text_reply("Hi."),
        text_reply("Done."),
        text_reply("Renamed."),
        text_reply("Nothing else."),
    ])
    .await;
    for text in [
        "Hello",
        "/swarm",
        "/swarm  Add a CLI and its tests.\nKeep the API. ",
        "Now rename the CLI.",
        "/swarm off",
        "What changed?",
    ] {
        say(&mut client, &session, text).await;
    }
    let requests = requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 4);
    let offered: Vec<bool> = requests
        .iter()
        .map(|r| tool_names(r).contains(&"swarm".to_string()))
        .collect();
    assert_eq!(offered, [false, true, true, false]);
    let mode: Vec<bool> = requests
        .iter()
        .map(|r| r["messages"][0]["content"].to_string().contains(MODE_LINE))
        .collect();
    assert_eq!(mode, [false, true, true, false]);
    assert_eq!(
        last_user_text(&requests[1]),
        "Use the `swarm` tool for this job. Give it a board of tasks that workers can do at the same time, and a verify command for the whole job.\n\nAdd a CLI and its tests.\nKeep the API."
    );
    assert_eq!(last_user_text(&requests[2]), "Now rename the CLI.");
    let chunks: Vec<String> = client
        .updates("agent_message_chunk")
        .iter()
        .map(|u| u["content"]["text"].as_str().unwrap_or("").to_string())
        .collect();
    let count = |start: &str| chunks.iter().filter(|t| t.starts_with(start)).count();
    assert_eq!(
        count("Usage: /swarm <job> | /swarm on | /swarm off"),
        1,
        "{chunks:?}"
    );
    assert!(chunks.iter().any(|t| t.ends_with("Swarm mode is off.")));
    // The cost is said when the mode turns on. The reply of the model comes in the same message,
    // so an empty line keeps the two apart.
    assert_eq!(count("Swarm mode is on for this session."), 1, "{chunks:?}");
    assert!(
        chunks
            .iter()
            .any(|t| t.ends_with("Type /swarm off to turn it off.\n\n")),
        "{chunks:?}"
    );
    assert_eq!(count("Swarm mode is off. The agent works alone again."), 1);
}

#[tokio::test]
async fn swarm_on_needs_no_job_and_off_ends_the_mode() {
    let (mut client, session, _home, requests) =
        session_with(vec![text_reply("A."), text_reply("B.")]).await;
    for text in ["/swarm ON", "Build it.", "/swarm off", "Again."] {
        say(&mut client, &session, text).await;
    }
    let requests = requests.lock().unwrap().clone();
    let offered: Vec<bool> = requests
        .iter()
        .map(|r| tool_names(r).contains(&"swarm".to_string()))
        .collect();
    assert_eq!(offered, [true, false]);
    assert_eq!(last_user_text(&requests[0]), "Build it.");
    assert!(
        !requests[1]["messages"][0]["content"]
            .to_string()
            .contains("The `swarm` tool runs a job as a team")
    );
}

#[tokio::test]
async fn a_swarm_runs_its_board_and_a_fix_round() {
    let swarm_args = json!({
        "goal": "Make the note.",
        "tasks": [
            {"id": "t1", "title": "write the note", "prompt": "Write note.txt with hi."},
            {"id": "t2", "title": "check the note", "prompt": "Read note.txt.", "depends_on": ["t1"]},
        ],
        "verify": "note.txt holds hi.",
        "workers": 1,
    });
    let (client, home, requests) = run_prompt(
        vec![
            tool_calls(&[("swarm", swarm_args)]),
            tool_calls(&[("board", json!({"action": "note", "text": "I own note.txt"}))]),
            write_call("note.txt", "hi\n"),
            text_reply("Wrote note.txt."),
            text_reply("Checked note.txt."),
            text_reply("FAIL\n- note.txt: add a second line"),
            text_reply("Added the line."),
            text_reply("PASS"),
            text_reply("done"),
        ],
        "[swarm]\nenabled = true\n",
    )
    .await;
    let work = dunce::canonicalize(home.path().join("work")).unwrap();
    assert_eq!(
        std::fs::read_to_string(work.join("note.txt")).unwrap(),
        "hi\n"
    );
    // The session asks about `swarm` and about the worker's `write`; not about `board`.
    let asked = questions(&client);
    let titles: Vec<&str> = asked.iter().filter_map(|q| q["title"].as_str()).collect();
    assert_eq!(titles.len(), 2, "{titles:?}");
    assert_eq!(titles[0], "swarm");
    // The client's card has the start of the goal as its title.
    let starts = client.updates("tool_call");
    assert_eq!(starts[0]["title"], "swarm Make the note.");
    assert!(
        titles[1].starts_with("write (workflow sub-agent in"),
        "{titles:?}"
    );
    // X16: the swarm call itself has no pi/origin; the worker's write carries actor/taskId/parentToolCallId.
    assert!(asked[0]["_meta"].get("pi/origin").is_none(), "{}", asked[0]);
    let swarm_call_id = starts[0]["toolCallId"].as_str().unwrap();
    assert_eq!(
        asked[1]["_meta"]["pi/origin"],
        json!({
            "kind": "subagent",
            "actor": "w1",
            "taskId": "t1",
            "parentToolCallId": swarm_call_id,
        })
    );

    let requests = requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 9);
    // A worker has the coding tools and `board`, and no `task` or `swarm`.
    assert_eq!(
        tool_names(&requests[1]),
        [
            "read", "bash", "edit", "write", "grep", "find", "ls", "board"
        ]
    );
    let t1 = requests[1]["messages"][1].to_string();
    assert!(t1.contains("Your task (t1): write the note"), "{t1}");
    // t2 waited for t1 and sees its result and the note.
    let t2 = requests[4]["messages"][1].to_string();
    assert!(t2.contains("Your task (t2): check the note"), "{t2}");
    assert!(
        t2.contains("[done] t1: write the note [w1] -> Wrote note.txt."),
        "{t2}"
    );
    assert!(t2.contains("- w1: I own note.txt"), "{t2}");
    // The verifier reads and runs commands only.
    assert_eq!(
        tool_names(&requests[5]),
        ["read", "bash", "grep", "find", "ls"]
    );
    assert!(
        requests[5]["messages"][1]
            .to_string()
            .contains("You are the verifier of a swarm.")
    );
    // The finding became the task fix1-1.
    let fix = requests[6]["messages"][1].to_string();
    assert!(
        fix.contains("Your task (fix1-1): note.txt: add a second line"),
        "{fix}"
    );

    let result = requests[8]["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(result["role"], "tool");
    let text = result.to_string();
    assert!(
        text.contains("Swarm finished. Verifier: PASS (after 2 check(s))."),
        "{text}"
    );
    assert!(text.contains("Result of t2 (w1):"), "{text}");
    let all_updates = client.updates("tool_call_update");
    let last = all_updates.last().unwrap().clone();
    assert_eq!(last["status"], "completed");
    assert!(
        last.to_string().contains("verifier PASS") || last.to_string().contains("Swarm finished"),
        "{last}"
    );
    // X16: final completed update does not store subagentEvents (Rule R5), while partial updates streamed them.
    assert!(last["_meta"].get("pi/subagentEvents").is_none(), "{last}");
    let streamed: Vec<Value> = all_updates
        .iter()
        .filter_map(|u| u["_meta"]["pi/subagentEvents"].as_array())
        .flatten()
        .cloned()
        .collect();
    assert!(
        !streamed.is_empty(),
        "expected X16 pi/subagentEvents in partial updates"
    );
    assert!(
        streamed
            .windows(2)
            .all(|w| w[0]["seq"].as_u64() < w[1]["seq"].as_u64()),
        "seqs must be strictly monotonic: {streamed:?}"
    );
    assert!(
        streamed.iter().any(|e| e["kind"] == "status"
            && e["actor"] == "w1"
            && e["taskId"] == "t1"
            && e["state"] == "started"),
        "{streamed:?}"
    );
    assert!(
        streamed
            .iter()
            .any(|e| e["kind"] == "tool_end" && e["actor"] == "w1" && e["toolName"] == "write"),
        "{streamed:?}"
    );
    assert!(
        streamed.iter().any(|e| e["kind"] == "text_delta"
            && e["actor"] == "w1"
            && e["text"].as_str().unwrap_or("").contains("Wrote note.txt.")),
        "{streamed:?}"
    );
    assert!(
        streamed.iter().any(|e| e["kind"] == "status"
            && e["actor"] == "verifier"
            && e["state"] == "verifier_done"
            && e["detail"] == "PASS"),
        "{streamed:?}"
    );
    // X14: the final card has the whole board; a card while it ran had t1 in hand.
    let card = &last["_meta"]["pi/progress"];
    assert_eq!(card["kind"], "swarm");
    assert_eq!(card["goal"], "Make the note.");
    assert_eq!(card["counts"], json!({"done": 3}));
    let ids: Vec<&str> = card["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["id"].as_str())
        .collect();
    assert_eq!(ids, ["t1", "t2", "fix1-1"]);
    assert!(
        all_updates.iter().any(|u| {
            u["_meta"]["pi/progress"]["tasks"][0]
                == json!({"id": "t1", "title": "write the note", "status": "doing", "worker": "w1"})
        }),
        "no card had t1 in hand"
    );
    // X15: the final update has the board as a table.
    let table = &last["_meta"]["pi/blocks"][0];
    assert_eq!(table["kind"], "table");
    assert_eq!(table["title"], "Board");
    let rows = table["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0][0], "t1 write the note");
    assert_eq!(rows[0][1], "done");
    assert_eq!(rows[0][2], "w1");
    assert!(table.get("more").is_none(), "{table}");
}

#[tokio::test]
async fn two_workers_take_two_free_tasks() {
    let swarm_args = json!({
        "goal": "Two notes.",
        "tasks": [
            {"id": "a", "title": "note a", "prompt": "Answer a."},
            {"id": "b", "title": "note b", "prompt": "Answer b."},
        ],
        "verify": "Both answered.",
    });
    let (_client, _home, requests) = run_prompt(
        vec![
            tool_calls(&[("swarm", swarm_args)]),
            text_reply("Done one."),
            text_reply("Done two."),
            text_reply("PASS"),
            text_reply("done"),
        ],
        "[swarm]\nenabled = true\nworkers = 2\n",
    )
    .await;
    let requests = requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 5);
    // Both workers start from a board where neither task is done yet: they ran together.
    let mut started: Vec<String> = Vec::new();
    for request in &requests[1..3] {
        let prompt = request["messages"][1].to_string();
        assert!(!prompt.contains("[done]"), "{prompt}");
        assert!(
            prompt.contains("[doing] a: note a [w1]") && prompt.contains("[doing] b: note b [w2]"),
            "{prompt}"
        );
        let worker = if prompt.contains("You are worker w1") {
            "w1"
        } else {
            "w2"
        };
        started.push(worker.to_string());
    }
    started.sort();
    assert_eq!(started, ["w1", "w2"]);
    let result = requests[4]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .to_string();
    assert!(result.contains("Verifier: PASS"), "{result}");
}

#[tokio::test]
async fn swarm_max_workers_config_allows_eight_workers() {
    let tasks: Vec<Value> = (1..=8)
        .map(|i| json!({"id": format!("t{i}"), "title": format!("note {i}"), "prompt": format!("Answer {i}.")}))
        .collect();
    let swarm_args = json!({
        "goal": "Eight notes.",
        "tasks": tasks,
        "verify": "All eight answered.",
        "workers": 8,
    });
    let mut bodies = vec![tool_calls(&[("swarm", swarm_args)])];
    for i in 1..=8 {
        bodies.push(text_reply(&format!("Done {i}.")));
    }
    bodies.push(text_reply("PASS"));
    bodies.push(text_reply("done"));
    let (_client, _home, requests) =
        run_prompt(bodies, "[swarm]\nenabled = true\nmax_workers = 8\n").await;
    let requests = requests.lock().unwrap().clone();
    // 1 parent tool call + 8 workers + 1 verifier + 1 final parent turn = 11 requests.
    assert_eq!(requests.len(), 11);
    let swarm_schema = requests[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == "swarm")
        .expect("swarm tool advertised");
    assert_eq!(
        swarm_schema["function"]["parameters"]["properties"]["workers"]["maximum"],
        json!(8)
    );
    let mut workers: Vec<String> = Vec::new();
    for request in &requests[1..9] {
        let prompt = request["messages"][1].to_string();
        for n in 1..=8 {
            let tag = format!("You are worker w{n}");
            if prompt.contains(&tag) {
                workers.push(format!("w{n}"));
            }
        }
    }
    workers.sort();
    assert_eq!(workers, ["w1", "w2", "w3", "w4", "w5", "w6", "w7", "w8"]);
}

/// When every worker task fails, `swarm` skips the verifier instead of running a full verifier
/// round on an empty board.
#[tokio::test]
async fn swarm_skips_verifier_when_every_task_fails() {
    let err_http =
        "HTTP/1.1 400 Bad Request\r\ncontent-type: text/plain\r\ncontent-length: 4\r\nconnection: close\r\n\r\nfail"
            .to_string();
    let bodies = vec![
        tool_calls(&[(
            "swarm",
            json!({
                "goal": "Audit",
                "tasks": [
                    {"id": "t1", "title": "first", "prompt": "check a"},
                    {"id": "t2", "title": "second", "prompt": "check b", "depends_on": ["t1"]},
                ],
                "verify": "check findings",
            }),
        )]),
        err_http,
        text_reply("done"),
    ];
    let (_client, _home, requests) = run_prompt(bodies, "[swarm]\nenabled = true\n").await;
    let requests = requests.lock().unwrap().clone();
    // 1 parent tool call + 1 failed worker (t1; t2 skipped) + 1 final parent turn = 3 requests;
    // no verifier request is sent.
    assert_eq!(
        requests.len(),
        3,
        "unexpected verifier request: {requests:?}"
    );
    let final_turn = requests[2].to_string();
    assert!(
        final_turn.contains("Verifier: NONE (after 0 check(s))."),
        "{final_turn}"
    );
}

/// The reviewer sample of `docs/PDD-KIT.md`, with a gateway id `<provider>/<family>/<model>`:
/// the definition loads from the home `agents` folder, the sub-agent asks the session's endpoint
/// for the model after the provider, and it has only the tools that the sample lists.
#[tokio::test]
async fn the_reviewer_sample_of_the_pdd_kit_page_runs_on_the_gateway_model() {
    // A Windows checkout can have CRLF line ends.
    let page = include_str!("../../../docs/PDD-KIT.md").replace("\r\n", "\n");
    let sample = page
        .split("```markdown\n")
        .nth(1)
        .and_then(|rest| rest.split("\n```").next())
        .expect("the page has the reviewer sample");
    assert!(sample.contains("name: pdd-reviewer-a"), "{sample}");
    let definition = sample.replace("<provider>/<family-a>/<model>", "openai/family-a/model-a");
    assert!(
        definition.contains("model: openai/family-a/model-a"),
        "{definition}"
    );

    let (url, requests) = fake_model(vec![
        tool_calls(&[(
            "task",
            json!({"description": "Review the plan", "prompt": "Review plans/a.md.", "agent": "pdd-reviewer-a"}),
        )]),
        text_reply("No problems found."),
        text_reply("done"),
    ])
    .await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, "ask");
    std::fs::create_dir(home.path().join("agents")).unwrap();
    std::fs::write(home.path().join("agents/pdd-reviewer-a.md"), definition).unwrap();
    let work = home.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let mut client = Client::spawn(
        home.path(),
        json!({"outcome": "selected", "optionId": "allow-once"}),
    );
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let new = client
        .call("session/new", json!({"cwd": work, "mcpServers": []}))
        .await;
    let session = new["result"]["sessionId"].as_str().unwrap().to_string();
    let result = client
        .call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": "go"}]}),
        )
        .await;
    assert_eq!(result["result"]["stopReason"], "end_turn");

    let requests = requests.lock().unwrap().clone();
    // The session's prompt names the definition, so the model can pick it.
    assert!(
        requests[0].to_string().contains("pdd-reviewer-a"),
        "{}",
        requests[0]
    );
    // The sub-agent: the gateway's model id, the sample's tools, the sample's prompt.
    assert_eq!(requests[1]["model"], "family-a/model-a");
    assert_eq!(
        tool_names(&requests[1]),
        ["read", "bash", "grep", "find", "ls"]
    );
    assert!(
        requests[1]
            .to_string()
            .contains("You review work of another agent for PDD Kit."),
        "{}",
        requests[1]
    );
    let last = client.updates("tool_call_update").pop().unwrap();
    assert!(last.to_string().contains("No problems found."), "{last}");
}

/// The `agent.toml` of `docs/PDD-KIT.md` reads with no note: the skills it disables, the bridge
/// on, the project trusted, the longer time for Auto.
#[test]
fn the_agent_toml_of_the_pdd_kit_page_reads_with_no_note() {
    // A Windows checkout can have CRLF line ends.
    let page = include_str!("../../../docs/PDD-KIT.md").replace("\r\n", "\n");
    let toml = page
        .split("```toml\n")
        .nth(1)
        .and_then(|rest| rest.split("\n```").next())
        .expect("the page has an agent.toml");
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("agent.toml"), toml).unwrap();
    let config = zycode_acp::config::load_config(home.path());
    assert!(config.notes.is_empty(), "{:?}", config.notes);
    assert_eq!(config.skills_dirs.len(), 3);
    assert_eq!(config.disabled_skills.len(), 14);
    assert!(config.pdd_kit.enabled && config.pdd_kit.mcp && !config.pdd_kit.pldb);
    assert_eq!(config.auto.bash_timeout_seconds, 1200.0);
}
