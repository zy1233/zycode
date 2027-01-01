//! The MCP servers of one session, and what the model and the user get from them (`manager.py`
//! of `pi-mcp`, design §5).
//!
//! One [`Manager`] belongs to one session. It owns a [`ServerConnection`] for every server that
//! the client passed, keeps their tools, holds the first turn back while a server starts, and
//! answers `/mcp`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use zycode_core::sync::LockExt as _;

use zycode_core::ToolRef;

use crate::apps::AppStore;
use crate::connection::{EventFn, ReadyFn, ServerConnection, State, ToolInfo};
use crate::names::public_name;
use crate::server::ClientMcpServer;
use crate::settings::Settings;
use crate::tool::{McpTool, ScriptMcpTool};
use crate::transport::describe_transport;

/// The name of the command (`/mcp`).
pub const COMMAND: &str = "mcp";
pub const COMMAND_DESCRIPTION: &str =
    "Show the MCP servers of this session (/mcp reconnect <name> to reconnect)";
pub const NO_SERVERS: &str = "The client passed no MCP servers for this session. If you set some up in your editor, start a new thread: some editors send the list before the project has loaded.";

/// How a notice reaches the user (`pi.notify`).
pub type Notify = Arc<dyn Fn(String) + Send + Sync>;

struct Shared {
    notify: Notify,
    taken: Vec<String>,
    /// (server, tool of the server) -> the name the model sees. A tool is registered once; a
    /// reconnect makes the same tool call the new session (through its connection).
    public: HashMap<(String, String), String>,
    /// The tools, in the order they were registered.
    tools: Vec<ToolRef>,
    /// The tools that a program of the model can call (code mode): those without a page, because
    /// the page is for the user, who does not see the calls of a program.
    script_tools: Vec<ToolRef>,
    said: HashSet<(String, String)>,
    /// The calls whose page can be opened (`None`: MCP Apps are off).
    apps: Option<Arc<AppStore>>,
}

impl Shared {
    /// Tell the user, once for each server and kind of event.
    fn say(&mut self, name: &str, kind: &str, text: String) -> Option<(Notify, String)> {
        self.said
            .insert((name.to_string(), kind.to_string()))
            .then(|| (self.notify.clone(), text))
    }
}

fn say(shared: &Mutex<Shared>, name: &str, kind: &str, text: String) {
    // the notice is sent outside the lock: it may take locks of its own
    let notice = shared.lock_ignore_poison().say(name, kind, text);
    if let Some((notify, text)) = notice {
        notify(text);
    }
}

pub struct Manager {
    /// In the order the client passed them.
    connections: Vec<Arc<ServerConnection>>,
    repeated: Vec<String>,
    barrier_wait: std::time::Duration,
    started: Mutex<bool>,
    shared: Arc<Mutex<Shared>>,
}

impl Manager {
    pub fn new(
        servers: Vec<ClientMcpServer>,
        cwd: Option<PathBuf>,
        home: PathBuf,
        settings: Settings,
        notify: Notify,
    ) -> Self {
        let shared = Arc::new(Mutex::new(Shared {
            notify,
            taken: Vec::new(),
            public: HashMap::new(),
            tools: Vec::new(),
            script_tools: Vec::new(),
            said: HashSet::new(),
            apps: settings.apps.then(Arc::default),
        }));
        // The callbacks hold the shared state weakly: the tools in it hold the connections.
        let weak: Weak<Mutex<Shared>> = Arc::downgrade(&shared);
        let on_ready: ReadyFn = {
            let weak = weak.clone();
            Arc::new(
                move |connection: &Arc<ServerConnection>, tools: Vec<ToolInfo>| {
                    if let Some(shared) = weak.upgrade() {
                        register(&shared, connection, &tools);
                    }
                },
            )
        };
        let on_event: EventFn = Arc::new(move |name: &str, kind: &str, text: String| {
            if let Some(shared) = weak.upgrade() {
                say(&shared, name, kind, text);
            }
        });
        let mut connections: Vec<Arc<ServerConnection>> = Vec::new();
        let mut repeated = Vec::new();
        for server in servers {
            if connections.iter().any(|c| c.name() == server.name) {
                // a client bug: the first one is used
                repeated.push(server.name);
                continue;
            }
            connections.push(ServerConnection::new(
                server,
                cwd.clone(),
                home.clone(),
                settings,
                on_ready.clone(),
                on_event.clone(),
            ));
        }
        Self {
            connections,
            repeated,
            barrier_wait: settings.barrier_wait,
            started: Mutex::new(false),
            shared,
        }
    }

    pub fn connections(&self) -> &[Arc<ServerConnection>] {
        &self.connections
    }

    fn connection(&self, name: &str) -> Option<&Arc<ServerConnection>> {
        self.connections.iter().find(|c| c.name() == name)
    }

    /// The tools of the servers that have been ready, in the order they came.
    pub fn tools(&self) -> Vec<ToolRef> {
        self.shared.lock_ignore_poison().tools.clone()
    }

    /// The same tools for a program of the model ([`ScriptMcpTool`]), without those that have a
    /// page.
    pub fn script_tools(&self) -> Vec<ToolRef> {
        self.shared.lock_ignore_poison().script_tools.clone()
    }

    /// The calls whose page can be opened (`None`: MCP Apps are off).
    pub fn apps(&self) -> Option<Arc<AppStore>> {
        self.shared.lock_ignore_poison().apps.clone()
    }

    /// The name that the model sees of a tool of a server (`None`: the model does not have it).
    pub fn public_name(&self, server: &str, tool: &str) -> Option<String> {
        let key = (server.to_string(), tool.to_string());
        self.shared.lock_ignore_poison().public.get(&key).cloned()
    }

    // -- life ---------------------------------------------------------------------------

    /// Start every server. Each one runs in a task of its own; nothing is awaited.
    pub fn start(&self) {
        {
            let mut started = self.started.lock_ignore_poison();
            if *started {
                return;
            }
            *started = true;
        }
        for name in &self.repeated {
            say(
                &self.shared,
                name,
                "repeated",
                format!(
                    "The client passed the MCP server name \"{name}\" twice. Only the first is used."
                ),
            );
        }
        for connection in &self.connections {
            connection.start();
        }
    }

    /// End every server (the session is over).
    pub async fn close(&self) {
        futures::future::join_all(self.connections.iter().map(|c| c.close())).await;
    }

    /// The turn barrier: wait until the servers that are starting are ready, or give up.
    ///
    /// The first turn waits at most `BARRIER_WAIT` (`Settings::barrier_wait`), so that it sees the tools of a server that
    /// starts quickly. A server that needs longer goes on in the background, its tools join in a
    /// later turn, and later turns do not wait for it again. Returns at once when nothing is
    /// starting. Only the waiting ends when the turn is cancelled: the servers go on.
    pub async fn wait_started(&self) {
        let waiting: Vec<&Arc<ServerConnection>> = self
            .connections
            .iter()
            .filter(|c| c.state() == State::Starting && !c.barrier_spent())
            .collect();
        if waiting.is_empty() {
            return;
        }
        let all = futures::future::join_all(waiting.iter().map(|c| c.wait_started()));
        let _ = tokio::time::timeout(self.barrier_wait, all).await;
        for connection in waiting {
            if connection.state() == State::Starting {
                connection.spend_barrier();
                say(
                    &self.shared,
                    connection.name(),
                    "slow",
                    format!(
                        "MCP server \"{}\" is still starting. Its tools join in a later turn.",
                        connection.name()
                    ),
                );
            }
        }
    }

    // -- /mcp ---------------------------------------------------------------------------

    /// The text for `/mcp` (the servers) and `/mcp reconnect <name>`.
    pub async fn command(&self, args: &str) -> String {
        let words: Vec<&str> = args.split_whitespace().collect();
        let Some(first) = words.first() else {
            return self.status().await;
        };
        if *first != "reconnect" {
            return "Use /mcp to see the servers, or /mcp reconnect <name> to connect one again."
                .into();
        }
        let name = words[1..].join(" ");
        if name.is_empty() {
            return "Use /mcp reconnect <name>.".into();
        }
        let Some(connection) = self.connection(&name) else {
            let known: Vec<&str> = self.connections.iter().map(|c| c.name()).collect();
            let known = if known.is_empty() {
                "none".to_string()
            } else {
                known.join(", ")
            };
            return format!("No MCP server is named \"{name}\". The servers are: {known}.");
        };
        if let Err(text) = connection.reconnect().await {
            return text;
        }
        line(connection)
    }

    pub async fn status(&self) -> String {
        if self.connections.is_empty() {
            return NO_SERVERS.into();
        }
        futures::future::join_all(self.connections.iter().map(|c| c.probe())).await;
        let mut lines = vec![format!("MCP servers ({}):", self.connections.len())];
        lines.extend(self.connections.iter().map(|c| line(c)));
        lines.join("\n")
    }
}

/// Register the tools of a server that is ready (new ones only, after a reconnect). A tool whose
/// `_meta.ui.visibility` leaves the model out is for the pages of its server only, whether MCP
/// Apps are on or not.
fn register(shared: &Mutex<Shared>, connection: &Arc<ServerConnection>, tools: &[ToolInfo]) {
    let mut shared = shared.lock_ignore_poison();
    for info in tools {
        let key = (connection.name().to_string(), info.name.clone());
        if !info.ui.model || shared.public.contains_key(&key) {
            continue;
        }
        let name = public_name(connection.name(), &info.name, &mut shared.taken);
        let tool = Arc::new(McpTool::new(
            connection.clone(),
            info,
            name.clone(),
            shared.apps.clone(),
        ));
        if !tool.has_page() {
            shared
                .script_tools
                .push(Arc::new(ScriptMcpTool(tool.clone())));
        }
        shared.tools.push(tool);
        shared.public.insert(key, name);
    }
}

fn line(connection: &ServerConnection) -> String {
    let how = describe_transport(&connection.server);
    let error = connection.error().unwrap_or_else(|| "None".into());
    let detail = match connection.state() {
        State::Ready => {
            let count = connection.tool_count();
            format!("ready, {count} tool{}", if count == 1 { "" } else { "s" })
        }
        State::Starting => "starting".into(),
        State::Failed => {
            let mut detail = format!("failed: {error}");
            if let Some(path) = connection.log_path() {
                detail.push_str(&format!(" (log: {})", path.display()));
            }
            detail
        }
        State::Dead => format!("stopped: {error}. The next tool call connects it again"),
        other => other.as_str().into(),
    };
    format!("- {}: {how}, {detail}", connection.name())
}
