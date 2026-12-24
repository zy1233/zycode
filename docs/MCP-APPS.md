# MCP Apps: the pages of MCP tools

An MCP server can send an interactive page with the result of a tool, for example a chart or a form. This is the MCP extension `io.modelcontextprotocol/ui` (version 2026-01-26). The zycode desktop app shows such a page in the chat.

**MCP Apps are off by default, and only the Rust engine (`pi-rust`) has them.** The desktop app runs on this engine by default.

## 1. Turn it on

1. Add the MCP server to `~/.zycode/mcp.json`, or in the settings of the desktop app.
2. Add this to `~/.zycode/agent.toml`:

   ```toml
   [mcp_apps]
   enabled = true
   ```

3. Start a new session. A tool whose server has a page for it then shows a card under the message, with a button that opens the page.

A page opens only when you press the button. It runs code that the MCP server wrote, so turn this on for servers that you trust.

## 2. Where it works

| Client | Pages |
|--------|-------|
| Desktop app on macOS and Windows | In the chat (WebView) |
| Desktop app on Linux | In the chat with WebKitGTK 6.0. In your browser where that is missing, or where the system does not let it start its sandbox (Ubuntu 24.04 can do this) |
| `zypi`, VS Code, the Agents window, the chat gateway, a remote device | Not shown. The text result shows as before |

## 3. What a page can do

- It can call the tools of **its own MCP server** only. Each call has the same permission check as a call of the model: a permission card names the server, and Plan mode and Project Trust apply.
- It can read the resources of its own server.
- It can ask to open an `http` or `https` link. The desktop app shows the full address and asks you first.
- It can load from, and connect to, only the addresses that its server declared. An address that it did not declare is blocked.
- It cannot use the camera, the microphone or your location, open a new window, read the files of your project, or read the chat.
- It cannot put text into the chat or into the context of the model (`ui/message` and `ui/update-model-context` are refused).

## 4. How it works

The engine keeps the arguments and the raw result of a call that has a page (at most 32 calls and 4 MiB for each result). When you open the page, the engine reads its HTML from the MCP server (at most 2 MiB, 20 seconds) and starts two listeners on `127.0.0.1`:

| Listener | What it serves |
|----------|----------------|
| Host page | Our page. It holds the frame, speaks the MCP Apps protocol with the page in it, and passes tool calls to the engine |
| App page | The HTML of the MCP server, on another origin |

- Each listener has its own key of 256 random bits in its address, and checks the `Host` of each request. Calls also need the `Origin` of the host page.
- The policy that the server declared goes out as a `Content-Security-Policy` header, so the HTML cannot loosen it.
- The host page allows its frame to show the app's origin only. This stops an app that navigates its own frame to another address to get around its policy (GHSA-h9j8-vj8g-v3gg).
- A page ends when you close it, when its session closes, or when more than 16 pages of a session are open (the oldest one ends).

The messages between engine, daemon and client are item X17 of [`docs/specs/2026-11-05-acp-extension-registry.md`](specs/2026-11-05-acp-extension-registry.md). The code is in `crates/zycode-mcp/src/apps.rs`, `crates/zycode-acp/src/mcp_apps.rs` (with `mcp_apps.html` and `mcp_apps.js`), and `apps/zycode-app/src/ade/mcpApps.ts` and `McpAppView.tsx`.

## 5. Known limits

- A page can be opened while its session is open. After you open a chat again, its older calls show text only.
- The tool calls that a page makes are not written to the chat, and the model does not see them.
- If you close a page while one of its calls waits for your permission, the permission card stays until you answer it.
- The button shows when the message is finished, not while the turn runs.
- A page that you scroll far away can load again when you come back.
- On Windows a page is drawn above the app, so it can cover an open menu.

## 6. Decisions

- 已定，桌面 App 默认用 Rust 引擎，先做 App 和 Rust 引擎的内嵌 WebView（用户，2026-12-24）。
- Not decided by the owner yet, and written this way so that work can start: off by default; the calls of a page use the permission rules of the model; the browser on Linux when WebKitGTK is missing; the button that opens a page. `zypi` and the Python engine come later.

## 7. What was tested

All on Linux, 2026-12-24, with a fake model and a test MCP server:

- **The engine and the daemon:** the listeners and their checks, the permission check, a refusal and the close, in automatic tests.
- **The desktop app:** the type check and all its headless tests. Also once by script in a real window (GTK 4, WebKitGTK 2.52): the page showed in the chat, a permission card named the page's server, a second turn did not load the page again, and a refused link stayed closed.
- **The box around a page:** in WebKitGTK, a hostile page tried to send data to another address with `fetch`, a beacon, a WebSocket, an image, a script and a frame, and to leave its frame with a link, a form, a refresh, a new window, a `blob:` page and the top page. No request arrived. As a control, the same navigation in a frame without our host page did arrive.

**Not tested:** Chromium and WebView2 (Windows), WKWebView (macOS), WebRTC as a way out, the browser fallback in a real browser, and a real MCP server with pages.
