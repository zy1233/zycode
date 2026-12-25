//! MCP Apps in the client: the extension in `initialize`, the tools that are not for the model,
//! the calls that keep what their page needs, and the page itself.

mod support;

use serde_json::{Value, json};
use support::*;
use tokio_util::sync::CancellationToken;
use zycode_mcp::Settings;

const APPS: &[(&str, &str)] = &[("PI_MCP_TEST_APPS", "1")];

fn on() -> Settings {
    Settings {
        apps: true,
        ..standard()
    }
}

#[tokio::test]
async fn the_client_says_that_it_shows_pages_only_when_apps_are_on() {
    for (settings, want) in [
        (
            on(),
            json!({"extensions": {"io.modelcontextprotocol/ui": {"mimeTypes": ["text/html;profile=mcp-app"]}}}),
        ),
        (standard(), json!({})),
    ] {
        let mut lab = Lab::new();
        let manager = lab
            .start_with(vec![stdio_server("mock", APPS)], settings, true)
            .await;
        let said = text(&manager, "mcp__mock__client_capabilities", json!({})).await;
        assert_eq!(serde_json::from_str::<Value>(&said).unwrap(), want);
        lab.close().await;
    }
}

/// A tool with `visibility: ["app"]` never reaches the model, also with MCP Apps off.
#[tokio::test]
async fn the_model_does_not_get_the_tools_of_the_page() {
    for settings in [on(), standard()] {
        let mut lab = Lab::new();
        let manager = lab
            .start_with(vec![stdio_server("mock", APPS)], settings, true)
            .await;
        let names = names(&manager);
        assert!(names.contains(&"mcp__mock__chart".to_string()));
        assert!(names.contains(&"mcp__mock__model_only".to_string()));
        assert!(!names.iter().any(|n| n.contains("refresh")), "{names:?}");
        assert_eq!(manager.public_name("mock", "refresh"), None);
        // `/mcp` says how many tools the model has, as in `pi-python`.
        let count = connection(&manager, "mock").tool_count();
        assert_eq!(count, names.len(), "{names:?}");
        let ui = connection(&manager, "mock").tool("refresh").unwrap().ui;
        assert!(ui.app && !ui.model);
        lab.close().await;
    }
}

#[tokio::test]
async fn a_call_keeps_its_arguments_and_raw_result_for_its_page() {
    let mut lab = Lab::new();
    let manager = lab
        .start_with(vec![stdio_server("mock", APPS)], on(), true)
        .await;
    let run = |name: &str, id: &str, args: Value| {
        let tool = tool(&manager, name);
        let id = id.to_string();
        async move {
            tool.execute(
                &id,
                args,
                CancellationToken::new(),
                std::sync::Arc::new(|_| {}),
            )
            .await
            .unwrap()
        }
    };
    let result = run("mcp__mock__chart", "call-1", json!({"title": "sales"})).await;
    assert_eq!(
        result.event_details,
        Some(
            json!({"mcpApp": {"server": "mock", "tool": "chart", "resourceUri": "ui://mock/chart"}})
        )
    );
    // The stored result says nothing of the page.
    assert_eq!(
        result.details,
        json!({"mcp": {"server": "mock", "tool": "chart"}})
    );

    let apps = manager.apps().unwrap();
    let call = apps.get("call-1").unwrap();
    assert_eq!(call.arguments, json!({"title": "sales"}));
    // The model gets no `structuredContent` next to text; the page gets it.
    assert_eq!(
        call.result["structuredContent"],
        json!({"points": [1, 2, 3]})
    );
    let page = call
        .connection
        .read_app(&call.resource_uri, &CancellationToken::new())
        .await
        .unwrap();
    assert!(page.html.contains("<p id=chart>"));
    assert_eq!(page.csp.connect, ["https://api.example.com"]);

    let plain = run("mcp__mock__echo", "call-2", json!({"text": "x"})).await;
    assert_eq!(plain.event_details, None);
    assert!(apps.get("call-2").is_none());

    run("mcp__mock__no_page", "call-3", json!({})).await;
    let missing = apps.get("call-3").unwrap();
    let error = missing
        .connection
        .read_app(&missing.resource_uri, &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(error.contains("Resource not found"), "{error}");

    for n in 0..zycode_mcp::apps::MAX_CALLS {
        run(
            "mcp__mock__chart",
            &format!("more-{n}"),
            json!({"title": "x"}),
        )
        .await;
    }
    assert!(apps.get("call-1").is_none(), "an old call is dropped");
    assert!(apps.get("more-0").is_some());
    lab.close().await;
}

#[tokio::test]
async fn with_apps_off_a_call_keeps_nothing() {
    let mut lab = Lab::new();
    let manager = lab.start(vec![stdio_server("mock", APPS)]).await;
    assert!(manager.apps().is_none());
    let result = tool(&manager, "mcp__mock__chart")
        .execute(
            "call-1",
            json!({"title": "sales"}),
            CancellationToken::new(),
            std::sync::Arc::new(|_| {}),
        )
        .await
        .unwrap();
    assert_eq!(result.event_details, None);
    lab.close().await;
}
