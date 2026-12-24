//! MCP Apps through ACP (register item X17): a tool call with a page, the page server, and the
//! calls that the page makes. The server is the test server of `zycode-mcp`.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use support::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The test server of `zycode-mcp`, next to `pi-rust` (built here when it is not there).
fn test_server() -> PathBuf {
    static BUILT: std::sync::Once = std::sync::Once::new();
    let pi = Path::new(env!("CARGO_BIN_EXE_pi-rust"));
    let path = pi.with_file_name(format!(
        "zycode-mcp-test-server{}",
        std::env::consts::EXE_SUFFIX
    ));
    BUILT.call_once(|| {
        if path.exists() {
            return;
        }
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let mut build = std::process::Command::new(cargo);
        build
            .args([
                "build",
                "-p",
                "zycode-pi-mcp",
                "--bin",
                "zycode-mcp-test-server",
            ])
            .current_dir(env!("CARGO_MANIFEST_DIR"));
        if pi.parent().and_then(|d| d.file_name()) == Some("release".as_ref()) {
            build.arg("--release");
        }
        assert!(build.status().unwrap().success());
    });
    path
}

struct World {
    _home: tempfile::TempDir,
    client: Client,
    session: String,
}

struct Setup {
    /// `[mcp_apps] enabled` of `agent.toml`.
    enabled: bool,
    /// The client says that it can show the pages.
    client_shows: bool,
    permission: &'static str,
    answer: &'static str,
}

const ON: Setup = Setup {
    enabled: true,
    client_shows: true,
    permission: "always-approve",
    answer: "allow-once",
};

impl World {
    /// A session whose model calls `chart` once.
    async fn open(setup: Setup) -> Self {
        let (url, _) = fake_model(vec![
            tool_call("mcp__mock__chart", &json!({"title": "</script><b>"})),
            text_reply("done"),
        ])
        .await;
        let home = tempfile::tempdir().unwrap();
        agent_toml(home.path(), &url, setup.permission);
        if setup.enabled {
            let file = home.path().join("agent.toml");
            let mut text = std::fs::read_to_string(&file).unwrap();
            text.push_str("\n[mcp_apps]\nenabled = true\n");
            std::fs::write(&file, text).unwrap();
        }
        let work = home.path().join("project");
        std::fs::create_dir(&work).unwrap();
        let answer = json!({"outcome": "selected", "optionId": setup.answer});
        let mut client = Client::spawn(home.path(), answer);
        client
            .call(
                "initialize",
                json!({"protocolVersion": 1, "clientCapabilities": {"_meta": {
                    "pi/capabilities": {"mcpApps": setup.client_shows}
                }}}),
            )
            .await;
        let server = json!({
            "name": "mock", "command": test_server(), "args": [],
            "env": [{"name": "PI_MCP_TEST_APPS", "value": "1"}],
        });
        let new = client
            .call("session/new", json!({"cwd": work, "mcpServers": [server]}))
            .await;
        let session = new["result"]["sessionId"].as_str().unwrap().to_string();
        client
            .call(
                "session/prompt",
                json!({"sessionId": session, "prompt": [{"type": "text", "text": "go"}]}),
            )
            .await;
        Self {
            _home: home,
            client,
            session,
        }
    }

    /// `_meta["pi/mcpApp"]` of the finished call.
    fn app(&self) -> Option<Value> {
        self.client
            .updates("tool_call_update")
            .iter()
            .find(|u| u["status"] == "completed")
            .and_then(|u| u["_meta"].get("pi/mcpApp").cloned())
    }

    async fn open_page(&mut self, tool_call_id: &str, more: Value) -> Value {
        let mut params = json!({"sessionId": self.session, "toolCallId": tool_call_id});
        for (key, value) in more.as_object().unwrap() {
            params[key] = value.clone();
        }
        self.client.call("_pi/session/mcp_app_open", params).await
    }

    /// A call of the page, while the client answers what the agent asks.
    async fn rpc(&mut self, page: &Page, method: &str, params: Value) -> Value {
        let body = json!({"method": method, "params": params}).to_string();
        let origin = page.origin();
        let headers = [("Origin", origin.as_str())];
        let request = page.request("POST", "rpc", &headers, &body);
        tokio::pin!(request);
        loop {
            tokio::select! {
                answer = &mut request => {
                    assert_eq!(answer.status, 200, "{}", answer.body);
                    return serde_json::from_str(&answer.body).unwrap();
                }
                // `call` reads what the agent sends, and answers a permission question.
                _ = self.client.call("session/list", json!({})) => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        }
    }

    fn questions(&self) -> Vec<String> {
        self.client
            .seen
            .iter()
            .filter(|m| m["method"] == "session/request_permission")
            .map(|m| {
                m["params"]["toolCall"]["title"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect()
    }
}

/// A page of the page server: `http://<host>/<key>/`.
struct Page {
    host: String,
    key: String,
}

struct Answer {
    status: u16,
    head: String,
    body: String,
}

impl Answer {
    fn header(&self, name: &str) -> &str {
        self.head
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{name}: ")))
            .unwrap_or("")
    }
}

impl Page {
    fn of(url: &str) -> Self {
        let rest = url.strip_prefix("http://").unwrap();
        let (host, key) = rest.split_once('/').unwrap();
        Self {
            host: host.to_string(),
            key: key.trim_end_matches('/').to_string(),
        }
    }

    fn origin(&self) -> String {
        format!("http://{}", self.host)
    }

    async fn get(&self) -> Answer {
        self.request("GET", "", &[], "").await
    }

    async fn request(
        &self,
        method: &str,
        rest: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Answer {
        let path = format!("/{}/{rest}", self.key);
        self.raw(method, &path, &self.host, headers, body)
            .await
            .expect("the page server answers")
    }

    /// `None`: nothing listens there any more, or it closed the connection.
    async fn raw(
        &self,
        method: &str,
        path: &str,
        host: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Option<Answer> {
        let port: u16 = self.host.rsplit_once(':').unwrap().1.parse().unwrap();
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .ok()?;
        let mut text = format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\n",
            body.len()
        );
        for (name, value) in headers {
            text.push_str(&format!("{name}: {value}\r\n"));
        }
        text.push_str("\r\n");
        text.push_str(body);
        stream.write_all(text.as_bytes()).await.ok()?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.ok()?;
        let (head, body) = answer.split_once("\r\n\r\n")?;
        Some(Answer {
            status: head.split(' ').nth(1)?.parse().ok()?,
            head: head.replace("\r\n", "\n"),
            body: body.to_string(),
        })
    }
}

/// What the script of the host page knows.
fn config_of(html: &str) -> Value {
    let start = html.find("id=\"config\">").unwrap() + "id=\"config\">".len();
    let end = start + html[start..].find("</script>").unwrap();
    serde_json::from_str(&html[start..end]).unwrap()
}

#[tokio::test]
async fn a_tool_call_with_a_page_opens_it_on_two_origins() {
    let mut world = World::open(ON).await;
    assert_eq!(
        world.app(),
        Some(json!({"server": "mock", "tool": "chart", "resourceUri": "ui://mock/chart"}))
    );
    let opened = world
        .open_page("call_t", json!({"theme": "dark", "locale": "zh-CN"}))
        .await;
    let url = opened["result"]["url"].as_str().expect("a url").to_string();
    let host = Page::of(&url);
    assert!(host.host.starts_with("127.0.0.1:"), "{url}");

    let answer = host.get().await;
    assert_eq!(answer.status, 200);
    let config = config_of(&answer.body);
    assert_eq!(config["arguments"], json!({"title": "</script><b>"}));
    assert_eq!(
        config["result"]["structuredContent"],
        json!({"points": [1, 2, 3]})
    );
    assert_eq!(config["hostContext"]["theme"], "dark");
    assert_eq!(config["hostContext"]["locale"], "zh-CN");
    assert_eq!(config["hostContext"]["toolInfo"]["tool"]["name"], "chart");

    // The frame may show the origin of the app and nothing else: an app that navigates its own
    // frame to another address is stopped by this policy, not by its own.
    let app = Page::of(config["appUrl"].as_str().unwrap());
    assert_ne!(app.host, host.host);
    assert_ne!(app.key, host.key);
    let policy = answer.header("content-security-policy");
    assert!(
        policy.contains(&format!("frame-src {};", app.origin())),
        "{policy}"
    );
    for part in [
        "default-src 'none'",
        "frame-ancestors 'none'",
        "base-uri 'none'",
    ] {
        assert!(policy.contains(part), "{policy}");
    }
    assert!(!policy.contains("unsafe"), "{policy}");
    let sandbox = "sandbox=\"allow-scripts allow-same-origin allow-forms\"";
    assert!(answer.body.contains(sandbox));

    let page = app.get().await;
    assert_eq!(page.status, 200);
    assert!(page.body.contains("<p id=chart>"));
    let policy = page.header("content-security-policy");
    assert!(
        policy.contains("connect-src https://api.example.com;"),
        "{policy}"
    );
    assert!(
        policy.contains(&format!("frame-ancestors {}", host.origin())),
        "{policy}"
    );
    assert!(page.header("permissions-policy").contains("camera=()"));

    // A browser tab: the app has a host name of its own.
    let opened = world.open_page("call_t", json!({"browser": true})).await;
    let host = Page::of(opened["result"]["url"].as_str().unwrap());
    let config = config_of(&host.get().await.body);
    let app = Page::of(config["appUrl"].as_str().unwrap());
    assert!(app.host.starts_with("app-") && app.host.contains(".localhost:"));
    assert_eq!(app.get().await.status, 200);

    // A web view of VS Code: it may frame the page, and the engine says where the inner page is.
    let opened = world
        .open_page("call_t", json!({"embed": "vscode", "browser": true}))
        .await;
    let host = Page::of(opened["result"]["url"].as_str().unwrap());
    let answer = host.get().await;
    let config = config_of(&answer.body);
    assert_eq!(config["embedded"], true);
    assert_eq!(config["appUrl"], opened["result"]["appUrl"]);
    let policy = answer.header("content-security-policy");
    assert!(
        policy.ends_with("frame-ancestors vscode-webview: vscode-file:"),
        "{policy}"
    );
    let app = Page::of(config["appUrl"].as_str().unwrap());
    assert!(app.host.starts_with("127.0.0.1:"));
    let page = app.get().await;
    let policy = page.header("content-security-policy");
    let ancestors = format!(
        "frame-ancestors {} vscode-webview: vscode-file:",
        host.origin()
    );
    assert!(policy.ends_with(&ancestors), "{policy}");
    assert_eq!(world.client.close().await, 0);
}

#[tokio::test]
async fn a_request_needs_the_key_the_host_and_the_origin() {
    let mut world = World::open(ON).await;
    let opened = world.open_page("call_t", json!({})).await;
    let host = Page::of(opened["result"]["url"].as_str().unwrap());
    let app = Page::of(
        config_of(&host.get().await.body)["appUrl"]
            .as_str()
            .unwrap(),
    );

    let status = |answer: Option<Answer>| answer.unwrap().status;
    for page in [&host, &app] {
        let path = format!("/{}/", page.key);
        assert_eq!(status(page.raw("GET", "/", &page.host, &[], "").await), 404);
        assert_eq!(
            status(page.raw("GET", "/x/", &page.host, &[], "").await),
            404
        );
        // A name that points at this computer (DNS rebinding).
        assert_eq!(
            status(page.raw("GET", &path, "evil.example", &[], "").await),
            404
        );
    }
    // The key of one page does not open the other.
    let crossed = format!("/{}/", app.key);
    assert_eq!(
        status(host.raw("GET", &crossed, &host.host, &[], "").await),
        404
    );

    let body = json!({"method": "tools/call", "params": {"name": "refresh"}}).to_string();
    let rpc = format!("/{}/rpc", host.key);
    let app_origin = app.origin();
    for origin in [
        None,
        Some("null"),
        Some("https://evil.example"),
        Some(app_origin.as_str()),
    ] {
        let headers: Vec<(&str, &str)> = origin.map(|o| ("Origin", o)).into_iter().collect();
        let answer = host.raw("POST", &rpc, &host.host, &headers, &body).await;
        assert_eq!(status(answer), 403, "{origin:?}");
    }
    let origin = host.origin();
    let good = [("Origin", origin.as_str())];
    let huge = [good[0], ("Content-Length", "99999999")];
    // (two lengths in one request)
    assert_eq!(
        status(host.raw("POST", &rpc, &host.host, &huge, "").await),
        400
    );
    assert_eq!(
        status(host.raw("POST", &rpc, &host.host, &good, "{").await),
        400
    );
    assert_eq!(world.client.close().await, 0);
}

#[tokio::test]
async fn a_page_calls_the_tools_of_its_server_after_the_permission_check() {
    let mut world = World::open(Setup {
        permission: "ask",
        ..ON
    })
    .await;
    assert_eq!(world.questions(), ["mcp__mock__chart"]);
    let opened = world.open_page("call_t", json!({})).await;
    let page = Page::of(opened["result"]["url"].as_str().unwrap());

    let call = |name: &str| json!({"name": name, "arguments": {"n": 1}});
    let answer = world.rpc(&page, "tools/call", call("refresh")).await;
    assert_eq!(answer["result"]["content"][0]["text"], "refresh: {\"n\":1}");
    assert_eq!(
        world.questions().last().unwrap(),
        "mcp__mock__refresh (asked by the page of the MCP server \"mock\")"
    );
    // A tool that says it only reads runs with no question, as for the model.
    let answer = world
        .rpc(&page, "tools/call", call("refresh_quietly"))
        .await;
    assert!(answer["result"].is_object(), "{answer}");
    assert_eq!(world.questions().len(), 2);

    // Not for the page: a tool for the model only, one that is not there, a built-in one.
    for name in ["model_only", "nothing", "write"] {
        let answer = world.rpc(&page, "tools/call", call(name)).await;
        let text = answer["error"]["message"].as_str().unwrap();
        assert!(text.contains("is not for pages"), "{answer}");
    }
    assert_eq!(world.questions().len(), 2);

    let read = json!({"uri": "ui://mock/chart"});
    let answer = world.rpc(&page, "resources/read", read).await;
    assert_eq!(answer["result"]["contents"][0]["uri"], "ui://mock/chart");
    let answer = world.rpc(&page, "tools/list", json!({})).await;
    assert_eq!(answer["error"]["code"], -32601);
    assert_eq!(world.client.close().await, 0);
}

#[tokio::test]
async fn a_no_of_the_user_reaches_the_page() {
    let mut world = World::open(ON).await;
    let session = world.session.clone();
    let mode = json!({"sessionId": session, "modeId": "ask"});
    world.client.call("session/set_mode", mode).await;
    world.client.permission_answer = json!({"outcome": "selected", "optionId": "reject-once"});
    let opened = world.open_page("call_t", json!({})).await;
    let page = Page::of(opened["result"]["url"].as_str().unwrap());
    let answer = world
        .rpc(&page, "tools/call", json!({"name": "refresh"}))
        .await;
    assert_eq!(answer["error"]["message"], "User denied permission");
    assert_eq!(world.questions().len(), 1);
    assert_eq!(world.client.close().await, 0);
}

#[tokio::test]
async fn a_page_ends_with_its_close_and_with_its_session() {
    let mut world = World::open(ON).await;
    let mut pages = Vec::new();
    for _ in 0..2 {
        let opened = world.open_page("call_t", json!({})).await;
        let id = opened["result"]["appId"].as_str().unwrap().to_string();
        pages.push((id, Page::of(opened["result"]["url"].as_str().unwrap())));
    }
    let gone = async |page: &Page| {
        let path = format!("/{}/", page.key);
        for _ in 0..100 {
            if page.raw("GET", &path, &page.host, &[], "").await.is_none() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    };
    let session = world.session.clone();
    let close = json!({"sessionId": session, "appId": pages[0].0});
    let answer = world
        .client
        .call("_pi/session/mcp_app_close", close.clone())
        .await;
    assert_eq!(answer["result"]["closed"], true);
    let again = world.client.call("_pi/session/mcp_app_close", close).await;
    assert_eq!(again["result"]["closed"], false);
    assert!(gone(&pages[0].1).await);
    assert_eq!(pages[1].1.get().await.status, 200);

    world
        .client
        .call("session/close", json!({"sessionId": session}))
        .await;
    assert!(gone(&pages[1].1).await);
    assert_eq!(world.client.close().await, 0);
}

#[tokio::test]
async fn a_call_with_no_page_is_refused_with_a_reason() {
    let mut world = World::open(ON).await;
    let answer = world.open_page("call_other", json!({})).await;
    assert_eq!(answer["error"]["data"]["reason"], "app_gone", "{answer}");
    let session = world.session.clone();
    let answer = world
        .client
        .call("_pi/session/mcp_app_open", json!({"sessionId": session}))
        .await;
    assert_eq!(answer["error"]["code"], -32602, "{answer}");
    assert_eq!(world.client.close().await, 0);
}

/// Off in `agent.toml` (the default), or a client that shows no pages: the server is not told
/// about pages, and no call offers one.
#[tokio::test]
async fn pages_need_the_setting_and_a_client_that_shows_them() {
    for setup in [
        Setup {
            enabled: false,
            ..ON
        },
        Setup {
            client_shows: false,
            ..ON
        },
    ] {
        let mut world = World::open(setup).await;
        assert_eq!(world.app(), None);
        let answer = world.open_page("call_t", json!({})).await;
        assert_eq!(answer["error"]["data"]["reason"], "app_gone", "{answer}");
        assert_eq!(world.client.close().await, 0);
    }
}

/// The script of the host page, with node (`tests/data/mcp_app_host_test.mjs`).
#[test]
fn the_script_of_the_host_page() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let run = std::process::Command::new("node")
        .arg(root.join("tests/data/mcp_app_host_test.mjs"))
        .arg(root.join("src/mcp_apps.js"))
        .output();
    match run {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipped: node is not on PATH");
        }
        Err(error) => panic!("{error}"),
        Ok(output) => assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        ),
    }
}
