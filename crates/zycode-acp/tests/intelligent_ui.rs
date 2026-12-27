//! Intelligent UI (X18) through ACP over stdio: `[intelligent_ui] enabled`, client capability
//! negotiation, independent interactive-session check, and system prompt rendering.
//! Mirrors `packages/pi-agent-cli/tests/test_intelligent_ui.py`.

mod support;

use serde_json::{Value, json};
use support::*;

fn all_v1_components() -> Vec<String> {
    let val: Value = serde_json::from_str(zycode_protocol::IUI_CATALOG_JSON).unwrap();
    val["components"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

fn system_prompt_of(request: &Value) -> String {
    request["messages"][0]["content"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

async fn run_session_prompt(
    enabled: bool,
    client_name: &str,
    client_capabilities: Value,
    session_meta: Option<Value>,
) -> (Value, String) {
    let (url, requests) = fake_model(vec![text_reply("ok")]).await;
    let home = tempfile::tempdir().unwrap();
    agent_toml(home.path(), &url, "ask");
    if enabled {
        let file = home.path().join("agent.toml");
        let mut text = std::fs::read_to_string(&file).unwrap();
        text.push_str("\n[intelligent_ui]\nenabled = true\n");
        std::fs::write(&file, text).unwrap();
    }
    let work = home.path().join("work");
    std::fs::create_dir(&work).unwrap();

    let mut client = Client::spawn(home.path(), json!({"outcome": "cancelled"}));
    let init = client
        .call(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": client_capabilities,
                "clientInfo": {"name": client_name, "version": "1.0.0"},
            }),
        )
        .await;
    let mut new_params = json!({"cwd": work, "mcpServers": []});
    if let Some(meta) = session_meta {
        new_params["_meta"] = meta;
    }
    let new = client.call("session/new", new_params).await;
    let session_id = new["result"]["sessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("{new}"))
        .to_string();
    let answer = client
        .call(
            "session/prompt",
            json!({"sessionId": session_id, "prompt": [{"type": "text", "text": "hi"}]}),
        )
        .await;
    assert_eq!(answer["result"]["stopReason"], "end_turn", "{answer}");
    let prompt = system_prompt_of(&requests.lock().unwrap()[0]);
    client.close().await;
    (init, prompt)
}

#[tokio::test]
async fn interactive_client_with_x18_receives_prompt_when_enabled() {
    let comps = all_v1_components();
    let (init, prompt) = run_session_prompt(
        true,
        "zycode-vscode",
        json!({
            "_meta": {
                "pi/capabilities": {
                    "intelligentUi": {"version": 1, "components": comps}
                }
            }
        }),
        // Independent of Plan mode (`_meta.planMode: false`).
        Some(json!({"planMode": false})),
    )
    .await;

    assert_eq!(
        init["result"]["_meta"]["pi/capabilities"]["intelligentUi"],
        json!({"version": 1})
    );
    let expected = zycode_protocol::render_intelligent_ui_prompt(&comps, false).unwrap();
    assert!(prompt.contains(&expected), "missing iui prompt:\n{prompt}");
    assert!(!prompt.contains("ask_user_question"));
}

#[tokio::test]
async fn setting_off_omits_capability_and_prompt() {
    let comps = all_v1_components();
    let (init, prompt) = run_session_prompt(
        false,
        "zycode-vscode",
        json!({
            "_meta": {
                "pi/capabilities": {
                    "intelligentUi": {"version": 1, "components": comps}
                }
            }
        }),
        None,
    )
    .await;

    assert!(
        init["result"]["_meta"]["pi/capabilities"]
            .get("intelligentUi")
            .is_none(),
        "{init}"
    );
    assert!(
        !prompt.contains("```iui"),
        "unexpected iui prompt:\n{prompt}"
    );
}

#[tokio::test]
async fn missing_or_boolean_x18_capability_omits_prompt() {
    let (_, prompt_missing) = run_session_prompt(true, "zycode-vscode", json!({}), None).await;
    assert!(!prompt_missing.contains("```iui"));

    let (_, prompt_bool) = run_session_prompt(
        true,
        "zycode-vscode",
        json!({"_meta": {"pi/capabilities": {"intelligentUi": true}}}),
        None,
    )
    .await;
    assert!(!prompt_bool.contains("```iui"));
}

#[tokio::test]
async fn chat_gateway_never_receives_intelligent_ui_prompt() {
    let comps = all_v1_components();
    let (_, prompt) = run_session_prompt(
        true,
        "zycode-chat",
        json!({
            "_meta": {
                "pi/capabilities": {
                    "intelligentUi": {"version": 1, "components": comps}
                }
            }
        }),
        None,
    )
    .await;

    assert!(
        !prompt.contains("```iui"),
        "chat gateway got iui prompt:\n{prompt}"
    );
}

/// The daemon announces X18 once for all its clients. It opens the session of a remote client
/// (the chat gateway, which cannot draw a view) with `_meta.intelligentUi: false`.
#[tokio::test]
async fn a_session_opened_without_views_gets_no_prompt_although_the_client_announced_x18() {
    let (_, prompt) = run_session_prompt(
        true,
        "zycode-daemon",
        json!({
            "_meta": {
                "pi/capabilities": {
                    "intelligentUi": {"version": 1, "components": all_v1_components()}
                }
            }
        }),
        Some(json!({"planMode": false, "intelligentUi": false})),
    )
    .await;

    assert!(!prompt.is_empty());
    assert!(
        !prompt.contains("```iui"),
        "unexpected iui prompt:\n{prompt}"
    );
}
